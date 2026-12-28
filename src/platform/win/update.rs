//! Atualização pelo GitHub. Só a janela usa. Quem baixa é o `curl.exe` do Windows: nenhuma biblioteca de rede no programa.
//! Nada é trocado sem conferir a assinatura da versão, o tamanho e o SHA-256 de cada arquivo.
use super::assinatura;
use crate::shared::{self, object_name};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering::SeqCst;
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::CloseHandle;

use windows::Win32::System::Threading::{GetExitCodeProcess, OpenMutexW, WaitForSingleObject, INFINITE, SYNCHRONIZATION_SYNCHRONIZE};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};

pub const REPO: &str = "MrKitanoX/ruitano";
const APP: &str = "Ruitano.exe";
const SETUP: &str = "Ruitano-Setup.exe";
const NET: &str = "Não consegui falar com o GitHub. Veja a internet e tente de novo.";

#[derive(Clone, Debug, PartialEq)]
struct Asset { url: String, size: u64, sha: String }
#[derive(Clone, Debug, PartialEq)]
pub struct Release { pub version: String, app: Asset, setup: Asset, /** onde está a assinatura */ sig: Option<String> }
impl Release {
    fn text(&self) -> String { assinatura::text(&self.version, &[(APP, self.app.size, &self.app.sha), (SETUP, self.setup.size, &self.setup.sha)]) }
}

/// Para fotografar a janela.
pub fn example() -> Release { let a = Asset { url: String::new(), size: 0, sha: String::new() }; Release { version: "9.9.9".into(), app: a.clone(), setup: a, sig: None } }
/// "v1.2.3" ou "1.2.3". Qualquer outra coisa não é uma versão.
fn number(v: &str) -> Option<[u32; 3]> {
    let mut p = v.trim().trim_start_matches('v').split('.').map(|x| x.parse().ok());
    let r = [p.next()??, p.next()??, p.next()??];
    p.next().is_none().then_some(r)
}
fn parse(json: &[u8]) -> Option<Release> {
    let j: serde_json::Value = serde_json::from_slice(json).ok()?;
    let version = number(j["tag_name"].as_str()?)?.map(|n| n.to_string()).join(".");
    let home = format!("https://github.com/{REPO}/releases/download/");
    let find = |name: &str| {
        let a = j["assets"].as_array()?.iter().find(|a| a["name"] == name)?;
        let url = a["browser_download_url"].as_str().filter(|u| u.starts_with(&home))?.to_string();
        let sha = a["digest"].as_str()?.strip_prefix("sha256:").filter(|s| s.len() == 64)?.to_ascii_lowercase();
        Some(Asset { url, sha, size: a["size"].as_u64().filter(|s| (100_000..200_000_000).contains(s))? })
    };
    let sig = j["assets"].as_array()?.iter().find(|a| a["name"] == assinatura::FILE).and_then(|a| a["browser_download_url"].as_str()).filter(|u| u.starts_with(&home)).map(str::to_string);
    Some(Release { version, app: find(APP)?, setup: find(SETUP)?, sig })
}

fn system(exe: &str) -> PathBuf { std::env::var_os("WINDIR").map_or("C:\\Windows".into(), PathBuf::from).join("System32").join(exe) }
fn curl() -> Command {
    let mut c = Command::new(system("curl.exe"));
    // -q: ignora o .curlrc do usuário
    c.args(["-q", "--silent", "--fail", "--location", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "10", "--speed-limit", "500", "--speed-time", "20", "--user-agent", "RUITANO"])
        .stdin(Stdio::null()).stderr(Stdio::null()).creation_flags(0x0800_0000 /* sem janela preta */);
    c
}
/// `None` = já está na mais nova.
pub fn check() -> Result<Option<Release>, String> {
    let o = curl().args(["--max-time", "20", "--header", "Accept: application/vnd.github+json"]).arg(format!("https://api.github.com/repos/{REPO}/releases/latest")).output().map_err(|_| NET)?;
    if !o.status.success() { return Err(NET.into()) }
    let r = parse(&o.stdout).ok_or("A página de versões do GitHub veio incompleta. Tente mais tarde.")?;
    if number(&r.version) <= number(env!("CARGO_PKG_VERSION")) { return Ok(None) }
    const FALSE: &str = "Saiu uma versão nova, mas sem a assinatura de quem faz o RUITANO. Por segurança, não vou instalar.";
    let o = curl().args(["--max-time", "20", "--max-filesize", "4096"]).arg(r.sig.as_ref().ok_or(FALSE)?).output().map_err(|_| NET)?;
    if !o.status.success() { return Err(NET.into()) }
    if !assinatura::genuine(&r.text(), &String::from_utf8_lossy(&o.stdout), &assinatura::KEYS) { return Err(FALSE.into()) }
    Ok(Some(r))
}

fn sha256(b: &[u8]) -> Option<String> { assinatura::sha256(b).map(|h| assinatura::hex(&h)) }
fn genuine(p: &Path, a: &Asset) -> bool { std::fs::read(p).is_ok_and(|b| b.len() as u64 == a.size && b.starts_with(b"MZ") && sha256(&b).as_deref() == Some(&a.sha)) }
fn download(a: &Asset, to: &Path, progress: &dyn Fn(f32)) -> Result<(), String> {
    let mut c = curl().arg("--max-filesize").arg(a.size.to_string()).arg("--output").arg(to).arg(&a.url).stdout(Stdio::null()).spawn().map_err(|_| NET)?;
    let ok = loop {
        match c.try_wait() { Ok(Some(s)) => break s.success(), Ok(None) => {} Err(_) => break false }
        progress(std::fs::metadata(to).map_or(0., |m| m.len() as f32 / a.size as f32).min(1.));
        std::thread::sleep(Duration::from_millis(100));
    };
    if ok && genuine(to, a) { return Ok(()) }
    let _ = std::fs::remove_file(to);
    Err(if ok { "O arquivo baixado não confere com o publicado. Nada foi trocado.".into() } else { NET.into() })
}

fn beside(exe: &Path, tail: &str) -> PathBuf { let mut s = exe.as_os_str().to_owned(); s.push(tail); s.into() }
/// O Windows não deixa apagar um programa aberto, mas deixa mudar o nome dele.
fn swap(exe: &Path, new: &Path) -> std::io::Result<()> {
    let old = beside(exe, ".antigo");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old)?;
    std::fs::rename(new, exe).inspect_err(|_| { let _ = std::fs::rename(&old, exe); })
}
/// Baixa, troca e abre a versão nova. Quando volta com `Ok`, esta já recebeu o pedido para fechar.
pub fn install(r: &Release, progress: &dyn Fn(f32)) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let new = beside(&exe, ".novo");
    // Instalado em Arquivos de Programas: a pasta é protegida, e quem troca é o instalador.
    if std::fs::File::create(&new).is_err() { return with_setup(r, progress) }
    download(&r.app, &new, progress)?;
    swap(&exe, &new).map_err(|_| "O Windows não deixou trocar o programa. Tente de novo ou baixe pelo site.")?;
    if Command::new(&exe).arg(AFTER).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().is_err() {
        let _ = std::fs::rename(&exe, &new);
        let _ = std::fs::rename(beside(&exe, ".antigo"), &exe);
        return Err("A versão nova não abriu. Voltei para a anterior.".into());
    }
    shared::open().quit.store(1, SeqCst);
    Ok(())
}
fn with_setup(r: &Release, progress: &dyn Fn(f32)) -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("ruitano-{}-{}", r.version, std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let f = dir.join(SETUP);
    download(&r.setup, &f, progress)?;
    // Daqui até o instalador terminar ninguém troca nem apaga o arquivo: o que foi conferido é o que abre.
    let _keep = std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::OpenOptions::new().read(true), 1 /* só leitura */).open(&f).map_err(|e| e.to_string())?;
    if !genuine(&f, &r.setup) { return Err("O arquivo baixado mudou antes de abrir. Nada foi trocado.".into()) }
    // O instalador pede para o RUITANO fechar, troca e abre de novo. Se falhar, volta tudo como estava.
    let file = HSTRING::from(f.as_path());
    let mut i = SHELLEXECUTEINFOW { cbSize: size_of::<SHELLEXECUTEINFOW>() as u32, fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC, lpVerb: w!("runas"), lpFile: PCWSTR(file.as_ptr()), lpParameters: w!("--silencioso --abrir"), nShow: 1, ..Default::default() };
    let mut code = 1u32;
    unsafe {
        if ShellExecuteExW(&mut i).is_err() { return Err("A atualização precisa da sua permissão na janela do Windows.".into()) }
        if !i.hProcess.is_invalid() { WaitForSingleObject(i.hProcess, INFINITE); let _ = GetExitCodeProcess(i.hProcess, &mut code); let _ = CloseHandle(i.hProcess); }
    }
    if code == 0 || code == 3010 { Ok(()) } else { Err("O instalador não terminou. A versão anterior continua valendo.".into()) }
}

/// Argumento da versão nova logo depois da troca.
pub const AFTER: &str = "--atualizado";
/// Espera a versão antiga sair (motor e janela), até 20 s.
pub fn wait_old() {
    let open = |n: &str| unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &HSTRING::from(object_name(n))).map(|h| { let _ = CloseHandle(h); }).is_ok() };
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(20) && (open(super::tray::MUTEX) || open("NitidoUi")) { std::thread::sleep(Duration::from_millis(50)) }
}
/// Apaga o que sobrou da última troca.
pub fn clean() {
    if let Ok(exe) = std::env::current_exe() { for t in [".antigo", ".novo"] { let _ = std::fs::remove_file(beside(&exe, t)); } }
    // As pastas de `with_setup`: só o instalador sai, e a pasta só se ficou vazia.
    for d in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten().filter(|d| d.file_name().to_string_lossy().starts_with("ruitano-")) {
        if std::fs::remove_file(d.path().join(SETUP)).is_ok() { let _ = std::fs::remove_dir(d.path()); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn json(tag: &str, home: &str, digest: &str) -> Vec<u8> {
        let a = |n: &str| format!(r#"{{"name":"{n}","size":5000000,"digest":"{digest}","browser_download_url":"{home}/{tag}/{n}"}}"#);
        format!(r#"{{"tag_name":"{tag}","assets":[{},{}]}}"#, a(SETUP), a(APP)).into_bytes()
    }
    #[test]
    fn le_a_versao_publicada() {
        let (home, sha) = (format!("https://github.com/{REPO}/releases/download"), format!("sha256:{}", "a".repeat(64)));
        let r = parse(&json("v1.10.2", &home, &sha)).unwrap();
        assert_eq!((r.version.as_str(), r.app.size), ("1.10.2", 5_000_000));
        assert_eq!((r.sig.clone(), r.text()), (None, format!("RUITANO 1.10.2\nRuitano.exe 5000000 {0}\nRuitano-Setup.exe 5000000 {0}\n", "a".repeat(64))));
        assert!(r.app.url.ends_with("/Ruitano.exe") && r.setup.url.ends_with("/Ruitano-Setup.exe"));
        assert!(number("0.10.0") > number("0.9.9") && number("v1.0") == None && number("1.0.0-beta") == None && number("1.2.3.4") == None);
        assert!(parse(&json("v1.0.0", "https://exemplo.com", &sha)).is_none(), "so baixa do proprio repositorio");
        assert!(parse(&json("v1.0.0", &home, "")).is_none(), "sem SHA-256 nao instala");
        assert!(parse(b"{}").is_none() && parse(b"<html>").is_none());
    }
    /// Busca, baixa e confere os dois arquivos publicados de verdade, numa pasta temporária. Não abre nada.
    #[test]
    #[ignore = "usa a internet"]
    fn publicada_de_verdade() {
        println!("procurar: {:?}", check().map(|r| r.map(|r| r.version)));
        let o = curl().arg(format!("https://api.github.com/repos/{REPO}/releases/latest")).output().unwrap();
        let r = parse(&o.stdout).expect("versao publicada completa");
        let d = std::env::temp_dir().join(format!("ruitano-rede-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for a in [&r.app, &r.setup] {
            let (f, last) = (d.join("x.exe.novo"), std::cell::Cell::new(0f32));
            let t = Instant::now();
            download(a, &f, &|p| { assert!(p >= last.get()); last.set(p) }).unwrap();
            println!("{} {} bytes em {:?}", a.url, a.size, t.elapsed());
            let exe = d.join("x.exe");
            std::fs::write(&exe, b"antigo").unwrap();
            swap(&exe, &f).unwrap();
            assert!(genuine(&exe, a));
            let bad = Asset { sha: "0".repeat(64), ..a.clone() };
            assert!(download(&bad, &f, &|_| {}).is_err() && !f.exists(), "arquivo trocado no caminho e recusado");
        }
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn troca_so_arquivo_verdadeiro() {
        assert_eq!(sha256(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let d = std::env::temp_dir().join(format!("ruitano-troca-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (exe, new) = (d.join("a.exe"), d.join("a.exe.novo"));
        std::fs::write(&exe, b"MZ antigo").unwrap();
        std::fs::write(&new, b"MZ novo").unwrap();
        let a = Asset { url: String::new(), size: 7, sha: sha256(b"MZ novo").unwrap() };
        assert!(genuine(&new, &a) && !genuine(&exe, &a) && !genuine(&new, &Asset { size: 8, ..a.clone() }));
        swap(&exe, &new).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ novo");
        assert!(swap(&exe, &d.join("nao-existe")).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ novo", "falhou: volta o que estava");
        let _ = std::fs::remove_dir_all(d);
    }
}
