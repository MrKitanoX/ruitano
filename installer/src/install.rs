//! Instalar, atualizar e desinstalar. Cada passo registra como se desfaz; qualquer erro volta tudo.
use crate::{app, driver::{self, Outcome}, payload::{self, Blob}, registry::{Root, Value}, Error, Result, Why, VERSION};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, io};
use windows::core::{w, Interface, HSTRING};
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;

pub const UNINSTALLER: &str = "Desinstalar.exe";
const LINK: &str = "RUITANO.lnk";
const KEY: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Ruitano";
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_ONCE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\RunOnce";
const RUN_APPROVED: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";

/// Onde mexer. `real()` é o PC; a simulação aponta tudo para uma pasta temporária.
pub struct Ctx {
    pub dir: PathBuf,
    pub menu: PathBuf,
    pub appdata: PathBuf,
    /// Para onde vai o desinstalador em uso, que só some ao reiniciar.
    pub trash: PathBuf,
    pub machine: Root,
    pub user: Root,
    pub shared: String,
    pub wait: Duration,
    /// Falso na simulação: driver, abertura do app e exclusão ao reiniciar viram só registro no log.
    pub real: bool,
    /// Teste: falha ao chegar no passo com este nome.
    pub fail_at: Option<String>,
    pub driver: &'static [Blob],
}

impl Ctx {
    pub fn real() -> Result<Self> {
        let folder = |id: &windows::core::GUID| -> Result<PathBuf> {
            unsafe {
                let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).why("Pasta do Windows não encontrada")?;
                let s = p.to_string().why("Pasta do Windows não encontrada");
                CoTaskMemFree(Some(p.0 as _));
                Ok(s?.into())
            }
        };
        Ok(Self {
            dir: folder(&FOLDERID_ProgramFiles)?.join("Ruitano"),
            menu: folder(&FOLDERID_CommonPrograms)?,
            appdata: folder(&FOLDERID_RoamingAppData)?.join("Nitido"),
            trash: folder(&FOLDERID_Windows)?.join("Temp"),
            machine: Root::MACHINE,
            user: Root::USER,
            shared: app::SHARED_NAME.into(),
            wait: Duration::from_secs(12),
            real: true,
            fail_at: None,
            driver: payload::DRIVER,
        })
    }
    pub fn exe(&self) -> PathBuf { self.dir.join(app::EXE) }
    pub fn installed_version(&self) -> Option<String> {
        if !self.exe().exists() { return None; }
        self.machine.read(KEY)?.iter().find(|v| v.name == "DisplayVersion").map(Value::as_text)
    }
    fn step(&self, name: &str) -> Result<()> {
        if self.fail_at.as_deref() == Some(name) { return Err(Error(format!("Falha simulada em \"{name}\""))); }
        Ok(())
    }
}

/// Avisa a janela: fração concluída e o que está acontecendo.
pub type Progress<'a> = &'a dyn Fn(f32, &str);

// ---------------------------------------------------------------- desfazer

enum Undo { Delete(PathBuf), Rename(PathBuf, PathBuf), Rmdir(PathBuf), Registry(Option<Vec<Value>>) }

struct Journal<'a> { ctx: &'a Ctx, steps: Vec<Undo> }
impl Journal<'_> {
    /// Volta tudo, do último para o primeiro. Devolve o que não deu para desfazer.
    fn rollback(mut self) -> Vec<String> {
        let mut bad = Vec::new();
        while let Some(u) = self.steps.pop() {
            let r = match &u {
                Undo::Delete(p) => ignore_missing(fs::remove_file(p)).map_err(|e| format!("{}: {e}", p.display())),
                Undo::Rename(from, to) => fs::rename(from, to).map_err(|e| format!("{}: {e}", to.display())),
                Undo::Rmdir(p) => ignore_missing(fs::remove_dir(p)).map_err(|e| format!("{}: {e}", p.display())),
                Undo::Registry(old) => self.ctx.machine.delete_key(KEY).and_then(|()| old.as_ref().map_or(Ok(()), |v| self.ctx.machine.write(KEY, v))).map_err(|e| e.0),
            };
            if let Err(e) = r { bad.push(e); }
        }
        bad
    }
}

fn ignore_missing(r: io::Result<()>) -> io::Result<()> { match r { Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()), r => r } }
fn with(p: &Path, suffix: &str) -> PathBuf { let mut s = p.as_os_str().to_owned(); s.push(suffix); s.into() }

// ---------------------------------------------------------------- instalar

#[derive(Debug)]
pub struct Installed { pub driver: Outcome, pub updated: bool }

#[derive(Debug)]
pub struct Failure {
    pub reason: String,
    /// Vazio = o PC ficou como estava.
    pub left: Vec<String>,
}

pub fn install(ctx: &Ctx, progress: Progress) -> std::result::Result<Installed, Failure> {
    let updated = ctx.exe().exists();
    let mut j = Journal { ctx, steps: Vec::new() };
    let mut closed = false;
    match run(ctx, &mut j, &mut closed, progress) {
        Ok(backups) => for b in backups { let _ = fs::remove_file(b); }, // se sobrar, a próxima instalação limpa
        Err(e) => {
            progress(0.0, "Desfazendo");
            let left = j.rollback();
            if closed && ctx.real && ctx.exe().exists() { app::launch(&ctx.exe()); }
            return Err(Failure { reason: e.0, left });
        }
    }
    // Só depois do aplicativo estar no lugar: um problema no driver nunca derruba a instalação.
    progress(0.85, "Preparando o microfone virtual");
    let driver = install_driver(ctx);
    progress(1.0, "Pronto");
    Ok(Installed { driver, updated })
}

fn run(ctx: &Ctx, j: &mut Journal, closed: &mut bool, progress: Progress) -> Result<Vec<PathBuf>> {
    progress(0.05, "Preparando os arquivos");
    let me = std::env::current_exe().and_then(fs::read).why("Não foi possível ler o instalador")?;
    let app = payload::APP.unpack()?;
    if !ctx.dir.exists() {
        fs::create_dir_all(&ctx.dir).why("Não foi possível criar a pasta do RUITANO")?;
        j.steps.push(Undo::Rmdir(ctx.dir.clone()));
    }
    let files = [(ctx.exe(), app), (ctx.dir.join(UNINSTALLER), me)];
    for (p, _) in &files {
        // Sobras de uma instalação interrompida (queda de energia): recupera a versão antiga.
        let old = with(p, ".antigo");
        if old.exists() { if p.exists() { let _ = fs::remove_file(&old); } else { fs::rename(&old, p).why("Não foi possível recuperar a instalação anterior")?; } }
    }
    progress(0.2, "Copiando os arquivos");
    for (i, (p, data)) in files.iter().enumerate() {
        let new = with(p, ".novo");
        j.steps.push(Undo::Delete(new.clone()));
        write_checked(&new, data)?;
        ctx.step("copiar")?;
        progress(0.35 + 0.15 * i as f32, "Copiando os arquivos");
    }

    progress(0.55, "Fechando o RUITANO, se estiver aberto");
    *closed = app::close(&ctx.shared, &ctx.exe(), ctx.wait)?;

    progress(0.65, "Trocando para a versão nova");
    let mut backups = Vec::new();
    for (p, _) in &files {
        if p.exists() {
            let old = with(p, ".antigo");
            fs::rename(p, &old).why("Não foi possível substituir a versão anterior")?;
            j.steps.push(Undo::Rename(old.clone(), p.clone()));
            backups.push(old);
        }
        fs::rename(with(p, ".novo"), p).why("Não foi possível gravar a versão nova")?;
        j.steps.push(Undo::Delete(p.clone()));
        ctx.step("trocar")?;
    }

    progress(0.75, "Criando o atalho");
    let link = ctx.menu.join(LINK);
    if link.exists() {
        // O backup fica na pasta do RUITANO, para não aparecer no menu Iniciar.
        let old = ctx.dir.join("atalho.antigo");
        let _ = fs::remove_file(&old);
        j.steps.push(Undo::Delete(old.clone()));
        fs::copy(&link, &old).why("Não foi possível guardar o atalho anterior")?;
        fs::remove_file(&link).why("Não foi possível trocar o atalho")?;
        j.steps.push(Undo::Rename(old.clone(), link.clone()));
        backups.push(old);
    }
    j.steps.push(Undo::Delete(link.clone()));
    shortcut(&link, &ctx.exe()).why("Não foi possível criar o atalho no menu Iniciar")?;
    ctx.step("atalho")?;

    progress(0.8, "Registrando em Aplicativos instalados");
    j.steps.push(Undo::Registry(ctx.machine.read(KEY)));
    let un = ctx.dir.join(UNINSTALLER);
    let kb = files.iter().map(|(_, d)| d.len() as u32 / 1024).sum();
    ctx.machine.write(KEY, &[
        Value::text("DisplayName", "RUITANO"),
        Value::text("DisplayVersion", VERSION),
        Value::text("Publisher", "RUITANO"),
        Value::text("DisplayIcon", &un.to_string_lossy()),
        Value::text("InstallLocation", &ctx.dir.to_string_lossy()),
        Value::text("UninstallString", &format!("\"{}\" --desinstalar", un.display())),
        Value::text("QuietUninstallString", &format!("\"{}\" --desinstalar --silencioso", un.display())),
        Value::number("EstimatedSize", kb),
        Value::number("NoModify", 1),
        Value::number("NoRepair", 1),
    ])?;
    ctx.step("registro")?;
    Ok(backups)
}

/// Grava, força para o disco e relê: disco cheio ou antivírus aparecem aqui, antes de tocar na versão antiga.
fn write_checked(p: &Path, data: &[u8]) -> Result<()> {
    use io::Write;
    let what = "Não foi possível copiar os arquivos";
    let mut f = fs::File::create(p).why(what)?;
    f.write_all(data).and_then(|()| f.sync_all()).why(what)?;
    drop(f);
    if fs::read(p).why(what)? != data { return Err(Error(format!("{what}: o conteúdo gravado não confere"))); }
    Ok(())
}

fn shortcut(link: &Path, target: &Path) -> windows::core::Result<()> {
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let r = (|| {
            let s: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            s.SetPath(&HSTRING::from(target))?;
            if let Some(d) = target.parent() { s.SetWorkingDirectory(&HSTRING::from(d))?; }
            s.SetDescription(w!("Filtro de ruído do microfone"))?;
            s.cast::<IPersistFile>()?.Save(&HSTRING::from(link), true)
        })();
        if init.is_ok() { CoUninitialize(); }
        r
    }
}

fn install_driver(ctx: &Ctx) -> Outcome {
    if ctx.driver.is_empty() { return Outcome::NotIncluded; }
    let dir = ctx.dir.join("driver");
    let put = || -> Result<()> {
        fs::create_dir_all(&dir).why("não foi possível copiar o driver")?;
        for b in ctx.driver { write_checked(&dir.join(b.name), &b.unpack()?)?; }
        Ok(())
    };
    let out = match put() {
        Err(e) => Outcome::Failed(e.0),
        Ok(()) => match driver::check_signature(&dir.join(driver::INF), &dir.join(driver::SYS), &dir.join(driver::CAT)) {
            Err(e) => Outcome::NotSigned(e.0),
            Ok(()) if ctx.real => driver::install(&dir.join(driver::INF)),
            Ok(()) => Outcome::Ready { reboot: false },
        },
    };
    // O Windows guarda a própria cópia do pacote; a nossa só servia para instalar.
    remove_driver_files(ctx);
    out
}

fn remove_driver_files(ctx: &Ctx) {
    let dir = ctx.dir.join("driver");
    for n in [driver::INF, driver::SYS, driver::CAT] { let _ = fs::remove_file(dir.join(n)); }
    let _ = fs::remove_dir(dir);
}

// ---------------------------------------------------------------- desinstalar

#[derive(Debug, Default)]
pub struct Removed { pub reboot: bool, pub left: Vec<String> }

/// Se o RUITANO não fechar, não mexe em nada. Depois disso segue até o fim e relata o que sobrou.
pub fn uninstall(ctx: &Ctx, settings: bool, progress: Progress) -> Result<Removed> {
    progress(0.1, "Fechando o RUITANO, se estiver aberto");
    app::close(&ctx.shared, &ctx.exe(), ctx.wait)?;
    let mut out = Removed::default();
    if ctx.real { app::restore_cable_name(&ctx.exe()); }
    progress(0.3, "Removendo o microfone virtual");
    if ctx.real {
        match driver::remove() {
            Ok(r) => out.reboot = r.unwrap_or(false),
            Err(e) => out.left.push(e.0),
        }
    }
    progress(0.6, "Removendo os arquivos");
    let mut del = |p: &Path| if let Err(e) = ignore_missing(fs::remove_file(p)) { out.left.push(format!("{}: {e}", p.display())); };
    del(&ctx.menu.join(LINK));
    for n in [app::EXE, "Ruitano.exe.novo", "Ruitano.exe.antigo", "Desinstalar.exe.novo", "Desinstalar.exe.antigo", "atalho.antigo"] { del(&ctx.dir.join(n)); }
    if settings {
        for n in ["config.json", "config.bak", "config.ruim", "config.tmp", "sons.json", "sons.bak", "sons.ruim", "sons.tmp"] { del(&ctx.appdata.join(n)); }
        // As cópias dos sons e as fotos: só o que o programa criou.
        let sons = ctx.appdata.join("sons");
        for f in fs::read_dir(&sons).into_iter().flatten().flatten() {
            let n = f.file_name();
            if ["som-", "foto-"].iter().any(|p| n.to_string_lossy().starts_with(p)) { del(&f.path()); }
        }
        let _ = fs::remove_dir(&sons);
        // As cópias de versões anteriores.
        let old = ctx.appdata.join("copias");
        for d in fs::read_dir(&old).into_iter().flatten().flatten().filter(|d| d.file_name().to_string_lossy().starts_with("antes-da-")) {
            for n in ["config.json", "sons.json"] { del(&d.path().join(n)); }
            let _ = fs::remove_dir(d.path());
        }
        let _ = fs::remove_dir(&old);
        let _ = fs::remove_dir(&ctx.appdata); // só se ficou vazia
    }
    remove_driver_files(ctx);
    remove_uninstaller(ctx, &mut out);
    // remove_dir nunca apaga conteúdo: arquivos que não são nossos ficam, e a pasta também.
    if let Err(e) = ignore_missing(fs::remove_dir(&ctx.dir)) { out.left.push(format!("{}: {e}", ctx.dir.display())); }

    progress(0.9, "Limpando o registro");
    ctx.user.delete_value(RUN, "Ruitano");
    ctx.user.delete_value(RUN_ONCE, "Ruitano");
    ctx.user.delete_value(RUN_APPROVED, "Ruitano");
    if let Err(e) = ctx.machine.delete_key(KEY) { out.left.push(e.0); }
    progress(1.0, "Pronto");
    Ok(out)
}

/// O desinstalador está em execução e não pode se apagar, mas pode ser movido. Sai da pasta e some ao reiniciar.
fn remove_uninstaller(ctx: &Ctx, out: &mut Removed) {
    let me = ctx.dir.join(UNINSTALLER);
    if !me.exists() || fs::remove_file(&me).is_ok() { return; }
    let away = ctx.trash.join(format!("nitido-{}.tmp", std::process::id()));
    let at = if fs::rename(&me, &away).is_ok() { away } else { me };
    if ctx.real {
        if let Err(e) = unsafe { MoveFileExW(&HSTRING::from(at.as_path()), None, MOVEFILE_DELAY_UNTIL_REBOOT) } { out.left.push(format!("{}: {e}", at.display())); }
    }
}
