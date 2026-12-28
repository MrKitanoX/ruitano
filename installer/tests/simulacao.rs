//! Tudo em pasta temporária, com registro privado em arquivo. Nada do sistema é alterado.
use nitido_setup::{app, driver, install::{self, Ctx, UNINSTALLER}, payload::{self, Blob}, registry::{Root, Value}, VERSION};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::{collections::BTreeMap, fs, path::{Path, PathBuf}, process::Command, time::{Duration, Instant}};

const KEY: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Ruitano";
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

fn sandbox(name: &str) -> (PathBuf, Ctx) {
    let b = std::env::temp_dir().join(format!("nitido-setup-teste-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&b);
    for d in ["pf", "menu", "appdata\\Nitido", "temp"] { fs::create_dir_all(b.join(d)).unwrap(); }
    let hive = Root::private(&b.join("reg.dat")).unwrap();
    let ctx = Ctx {
        dir: b.join("pf\\Ruitano"), menu: b.join("menu"), appdata: b.join("appdata\\Nitido"), trash: b.join("temp"), machine: hive, user: hive,
        shared: format!("Local\\NitidoTeste-{}-{name}", std::process::id()), wait: Duration::from_millis(700), real: false, fail_at: None, driver: &[],
    };
    (b, ctx)
}
fn quiet(_: f32, _: &str) {}

/// Retrato completo: arquivos (com conteúdo) e registro.
fn snapshot(ctx: &Ctx) -> (BTreeMap<PathBuf, Vec<u8>>, Option<Vec<Value>>) {
    fn walk(p: &Path, m: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for e in fs::read_dir(p).into_iter().flatten().flatten() {
            if e.path().is_dir() { m.insert(e.path(), vec![]); walk(&e.path(), m); } else { m.insert(e.path(), fs::read(e.path()).unwrap()); }
        }
    }
    let mut m = BTreeMap::new();
    for d in [ctx.dir.parent().unwrap(), &ctx.menu, &ctx.appdata, &ctx.trash] { walk(d, &mut m); }
    (m, ctx.machine.read(KEY))
}

#[test]
fn instala_atualiza_e_remove() {
    let (b, ctx) = sandbox("ciclo");
    let r = install::install(&ctx, &quiet).unwrap();
    assert!(!r.updated && r.driver == driver::Outcome::NotIncluded);
    assert_eq!(fs::read(ctx.exe()).unwrap(), payload::APP.unpack().unwrap());
    assert_eq!(fs::read(ctx.dir.join(UNINSTALLER)).unwrap(), fs::read(std::env::current_exe().unwrap()).unwrap());
    let link = fs::read(ctx.menu.join("RUITANO.lnk")).unwrap();
    let wide: Vec<u8> = "Ruitano.exe".encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert!(link.windows(wide.len()).any(|w| w == wide));
    assert_eq!(ctx.installed_version().as_deref(), Some(VERSION));
    let v = ctx.machine.read(KEY).unwrap();
    assert!(v.iter().any(|x| x.name == "UninstallString" && x.as_text().ends_with("Desinstalar.exe\" --desinstalar")));
    assert_eq!(fs::read_dir(&ctx.dir).unwrap().count(), 2, "sobrou arquivo temporário");

    fs::write(ctx.exe(), b"velho").unwrap();
    assert!(install::install(&ctx, &quiet).unwrap().updated);
    assert_eq!(fs::read(ctx.exe()).unwrap().len(), payload::APP.size);
    assert_eq!(fs::read_dir(&ctx.dir).unwrap().count(), 2);

    ctx.user.write(RUN, &[Value::text("Ruitano", "x"), Value::text("OutroApp", "y")]).unwrap();
    fs::write(ctx.appdata.join("config.json"), b"{}").unwrap();
    fs::write(ctx.dir.join("anotação do usuário.txt"), b"meu").unwrap();
    let r = install::uninstall(&ctx, false, &quiet).unwrap();
    assert!(ctx.appdata.join("config.json").exists());
    assert!(r.left.len() == 1 && ctx.dir.join("anotação do usuário.txt").exists(), "não pode apagar arquivo alheio: {:?}", r.left);
    assert_eq!(fs::read_dir(&ctx.dir).unwrap().count(), 1);
    assert!(ctx.machine.read(KEY).is_none() && !ctx.menu.join("RUITANO.lnk").exists());
    assert_eq!(ctx.user.read(RUN).unwrap().iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["OutroApp"]);

    fs::remove_file(ctx.dir.join("anotação do usuário.txt")).unwrap();
    install::install(&ctx, &quiet).unwrap();
    // sons e fotos saem junto; o que não é do programa fica
    let sons = ctx.appdata.join("sons");
    fs::create_dir_all(&sons).unwrap();
    for n in ["sons.json", "sons.bak"] { fs::write(ctx.appdata.join(n), b"{}").unwrap(); }
    for n in ["som-1.mp3", "foto-1.rgba", "meu.txt"] { fs::write(sons.join(n), b"x").unwrap(); }
    assert!(install::uninstall(&ctx, true, &quiet).unwrap().left.is_empty());
    assert_eq!(fs::read_dir(&sons).unwrap().map(|f| f.unwrap().file_name()).collect::<Vec<_>>(), ["meu.txt"]);
    fs::remove_dir_all(&sons).unwrap();
    install::install(&ctx, &quiet).unwrap();
    assert!(install::uninstall(&ctx, true, &quiet).unwrap().left.is_empty());
    assert!(!ctx.dir.exists() && !ctx.appdata.exists());
    let _ = fs::remove_dir_all(b);
}

#[test]
fn qualquer_falha_volta_ao_que_era() {
    for prior in [false, true] {
        let (b, mut ctx) = sandbox(if prior { "volta-atualizacao" } else { "volta-nova" });
        if prior {
            install::install(&ctx, &quiet).unwrap();
            fs::write(ctx.exe(), b"versao antiga").unwrap();
            ctx.machine.write(KEY, &[Value::text("DisplayVersion", "0.0.1"), Value::text("Extra", "fica")]).unwrap();
        }
        let before = snapshot(&ctx);
        for step in ["copiar", "trocar", "atalho", "registro"] {
            ctx.fail_at = Some(step.into());
            let f = install::install(&ctx, &quiet).unwrap_err();
            assert!(f.reason.contains(step) && f.left.is_empty(), "{step}: {f:?}");
            let after = snapshot(&ctx);
            assert_eq!(before.0.keys().collect::<Vec<_>>(), after.0.keys().collect::<Vec<_>>(), "{step} (havia versão: {prior})");
            assert!(before == after, "{step}: conteúdo ou registro diferente");
        }
        ctx.fail_at = None;
        install::install(&ctx, &quiet).unwrap();
        let _ = fs::remove_dir_all(b);
    }
}

#[test]
fn instalacao_interrompida_se_recupera() {
    let (b, ctx) = sandbox("energia");
    install::install(&ctx, &quiet).unwrap();
    // Faltou luz entre tirar a versão antiga e pôr a nova.
    fs::rename(ctx.exe(), ctx.dir.join("Ruitano.exe.antigo")).unwrap();
    fs::write(ctx.dir.join("Ruitano.exe.novo"), b"pela metade").unwrap();
    install::install(&ctx, &quiet).unwrap();
    assert_eq!(fs::read(ctx.exe()).unwrap().len(), payload::APP.size);
    assert_eq!(fs::read_dir(&ctx.dir).unwrap().count(), 2);
    let _ = fs::remove_dir_all(b);
}

/// Região igual à do RUITANO, com nome de teste.
fn shared(name: &str) -> &'static [AtomicU32] {
    use windows::{core::HSTRING, Win32::{Foundation::INVALID_HANDLE_VALUE, System::Memory::*}};
    unsafe {
        let h = CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, 128, &HSTRING::from(name)).unwrap();
        let v = MapViewOfFile(h, FILE_MAP_ALL_ACCESS, 0, 0, 128);
        let s = std::slice::from_raw_parts(v.Value as *const AtomicU32, 32);
        s[0].store(app::MAGIC, SeqCst);
        s
    }
}

/// Um programa qualquer do Windows faz o papel do RUITANO aberto.
fn fake_running(ctx: &Ctx, seconds: u32) -> std::process::Child {
    fs::copy("C:\\Windows\\System32\\PING.EXE", ctx.exe()).unwrap();
    let c = Command::new(ctx.exe()).args(["-n", &(seconds + 1).to_string(), "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    c
}

#[test]
fn fecha_o_nitido_com_educacao() {
    let (b, mut ctx) = sandbox("fechar");
    install::install(&ctx, &quiet).unwrap();
    let s = shared(&ctx.shared);

    // Não fecha: desiste sem encerrar à força, e tudo fica como estava.
    let mut p = fake_running(&ctx, 30);
    let before = snapshot(&ctx);
    let t = Instant::now();
    let f = install::install(&ctx, &quiet).unwrap_err();
    assert!(f.reason.contains("continua aberto") && f.left.is_empty(), "{f:?}");
    assert!(t.elapsed() >= ctx.wait && p.try_wait().unwrap().is_none(), "o processo não pode ser morto");
    assert!(before == snapshot(&ctx));
    assert_eq!(s[app::QUIT_INDEX].load(SeqCst), 0, "o pedido precisa ser retirado");
    assert!(install::uninstall(&ctx, true, &quiet).is_err());
    assert!(before == snapshot(&ctx));

    // Fecha ao ver Shared.quit.
    ctx.wait = Duration::from_secs(8);
    let w = std::thread::spawn(move || { while s[app::QUIT_INDEX].load(SeqCst) == 0 { std::thread::sleep(Duration::from_millis(20)); } p.kill().unwrap(); p.wait().unwrap(); });
    install::install(&ctx, &quiet).unwrap();
    w.join().unwrap();
    assert_eq!(fs::read(ctx.exe()).unwrap().len(), payload::APP.size);
    let _ = fs::remove_dir_all(b);
}

// ---------------------------------------------------------------- assinatura do driver

/// Um pacote de driver já presente no Windows, assinado pela Microsoft: (inf, sys, cat). Só leitura.
fn signed_packages() -> Vec<(PathBuf, PathBuf, PathBuf)> {
    let mut v = Vec::new();
    for d in fs::read_dir("C:\\Windows\\System32\\DriverStore\\FileRepository").unwrap().flatten() {
        let mut f: [Option<PathBuf>; 3] = Default::default();
        let mut n = [0; 3];
        for e in fs::read_dir(d.path()).into_iter().flatten().flatten() {
            if let Some(i) = e.path().extension().and_then(|x| ["inf", "sys", "cat"].iter().position(|k| x.eq_ignore_ascii_case(k))) { f[i] = Some(e.path()); n[i] += 1; }
        }
        if n == [1, 1, 1] { let [a, b, c] = f; v.push((a.unwrap(), b.unwrap(), c.unwrap())); }
        if v.len() == 3 { break; }
    }
    v
}

#[test]
fn assinatura_do_driver() {
    let (b, _) = sandbox("assinatura");
    let packs = signed_packages();
    assert!(!packs.is_empty(), "nenhum pacote assinado para comparar");
    for (inf, sys, cat) in &packs {
        driver::check_signature(inf, sys, cat).unwrap_or_else(|e| panic!("{} recusado: {e}", inf.display()));
        println!("aceito: {}", inf.file_name().unwrap().to_string_lossy());
        // Cópias adulteradas do mesmo pacote.
        let at = |p: &Path| b.join(p.file_name().unwrap());
        for p in [inf, sys, cat] { fs::copy(p, at(p)).unwrap(); }
        let (i, s, c) = (at(inf), at(sys), at(cat));
        driver::check_signature(&i, &s, &c).unwrap();
        let mut x = fs::read(&s).unwrap(); x[0x410] ^= 1; // primeira seção: fora da assinatura embutida, que não entra no hash
        fs::write(&s, x).unwrap();
        println!("  sys alterado: {}", driver::check_signature(&i, &s, &c).unwrap_err());
        fs::copy(sys, &s).unwrap();
        let mut x = fs::read(&i).unwrap(); x.extend(b"\r\n; a\r\n"); fs::write(&i, x).unwrap();
        println!("  inf alterado: {}", driver::check_signature(&i, &s, &c).unwrap_err());
        fs::copy(inf, &i).unwrap();
        fs::remove_file(&c).unwrap();
        println!("  sem catálogo: {}", driver::check_signature(&i, &s, &c).unwrap_err());
    }
    // O nosso INF, com .sys e .cat inventados.
    let ours = concat!(env!("CARGO_MANIFEST_DIR"), "/../driver/NitidoVirtualMic.inf");
    let (i, s, c) = (b.join(driver::INF), b.join(driver::SYS), b.join(driver::CAT));
    fs::copy(ours, &i).unwrap(); fs::write(&s, b"MZ").unwrap(); fs::write(&c, b"nada").unwrap();
    println!("nosso, sem assinatura: {}", driver::check_signature(&i, &s, &c).unwrap_err());
    let _ = fs::remove_dir_all(b);
}

#[test]
fn driver_sem_assinatura_nao_impede_o_app() {
    // Blobs que não descompactam também contam como falha do driver, nunca do aplicativo.
    static BAD: [Blob; 1] = [Blob { name: "NitidoVirtualMic.inf", size: 10, packed: b"lixo" }];
    let (b, mut ctx) = sandbox("drv");
    ctx.driver = &BAD;
    let r = install::install(&ctx, &quiet).unwrap();
    assert!(matches!(r.driver, driver::Outcome::Failed(_)), "{:?}", r.driver);
    assert!(ctx.exe().exists() && !ctx.dir.join("driver").exists());
    let _ = fs::remove_dir_all(b);
}
