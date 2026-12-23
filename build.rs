//! Embute icone (ID 1), manifesto e versao no .exe. Se o rc.exe nao existir, avisa e segue sem eles.
use std::{env, fs, path::{Path, PathBuf}, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/nitido.ico");
    println!("cargo:rerun-if-env-changed=NITIDO_RC");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") { return; }
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // vcruntime estatico: um Windows limpo nao tem VCRUNTIME140.dll. A UCRT continua a do sistema.
        for l in ["/NODEFAULTLIB:msvcrt.lib", "/NODEFAULTLIB:vcruntime.lib", "/NODEFAULTLIB:libucrt.lib", "/DEFAULTLIB:libcmt.lib", "/DEFAULTLIB:libvcruntime.lib", "/DEFAULTLIB:ucrt.lib"] {
            println!("cargo:rustc-link-arg-bins={l}");
        }
    }
    if let Err(e) = embutir() { println!("cargo:warning=sem icone/manifesto no executavel: {e}"); }
}

fn embutir() -> Result<(), String> {
    let out = PathBuf::from(env::var("OUT_DIR").map_err(|e| e.to_string())?);
    let raiz = PathBuf::from(env::var("CARGO_MANIFEST_DIR").map_err(|e| e.to_string())?);
    let ico = raiz.join("assets/nitido.ico");
    if !ico.is_file() { return Err("assets/nitido.ico nao encontrado".into()); }
    let versao = env::var("CARGO_PKG_VERSION").unwrap();
    let mut n: Vec<u16> = versao.split(['.', '-']).filter_map(|p| p.parse().ok()).collect();
    n.resize(4, 0);
    let nums = format!("{},{},{},{}", n[0], n[1], n[2], n[3]);
    fs::write(out.join("nitido.manifest"), MANIFESTO).map_err(|e| e.to_string())?;
    // \x00ED = i agudo: o texto do .rc fica em ASCII e nao depende da pagina de codigo
    let rc = format!("#pragma code_page(65001)
1 ICON \"{}\"
1 24 \"nitido.manifest\"
1 VERSIONINFO
FILEVERSION {nums}
PRODUCTVERSION {nums}
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK \"StringFileInfo\"
  BEGIN
    BLOCK \"041604B0\"
    BEGIN
      VALUE \"FileDescription\", L\"RUITANO\"
      VALUE \"ProductName\", L\"RUITANO\"
      VALUE \"InternalName\", L\"Ruitano\"
      VALUE \"OriginalFilename\", L\"Ruitano.exe\"
      VALUE \"FileVersion\", L\"{versao}\"
      VALUE \"ProductVersion\", L\"{versao}\"
    END
  END
  BLOCK \"VarFileInfo\"
  BEGIN
    VALUE \"Translation\", 0x0416, 0x04B0
  END
END
", ico.display().to_string().replace('\\', "/"));
    fs::write(out.join("nitido.rc"), rc).map_err(|e| e.to_string())?;
    let gnu = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu");
    let res = out.join(if gnu { "nitido.o" } else { "nitido.res" });
    let mut cmd = if gnu {
        let mut c = Command::new("x86_64-w64-mingw32-windres");
        c.args(["nitido.rc", "-O", "coff", "-o"]).arg(&res);
        c
    } else {
        let mut c = Command::new(achar_rc().ok_or("rc.exe nao encontrado (Windows SDK)")?);
        c.args(["/nologo", "/fo"]).arg(&res).arg("nitido.rc");
        c
    };
    let r = cmd.current_dir(&out).output().map_err(|e| e.to_string())?;
    if !r.status.success() { return Err(String::from_utf8_lossy(&r.stdout).replace(['\r', '\n'], " ")); }
    println!("cargo:rustc-link-arg-bins={}", res.display());
    // o link.exe geraria outro manifesto com o mesmo ID
    if !gnu { println!("cargo:rustc-link-arg-bins=/MANIFEST:NO"); }
    Ok(())
}

fn achar_rc() -> Option<PathBuf> {
    if let Some(p) = env::var_os("NITIDO_RC").map(PathBuf::from).filter(|p| p.is_file()) { return Some(p); }
    let pf = env::var_os("ProgramFiles(x86)").unwrap_or_else(|| "C:\\Program Files (x86)".into());
    let mut v: Vec<(Vec<u32>, PathBuf)> = fs::read_dir(Path::new(&pf).join("Windows Kits/10/bin")).ok()?.flatten()
        .map(|d| (d.file_name().to_string_lossy().split('.').filter_map(|x| x.parse().ok()).collect(), d.path().join("x64/rc.exe")))
        .filter(|(_, p): &(Vec<u32>, PathBuf)| p.is_file()).collect();
    v.sort();
    v.pop().map(|x| x.1)
}

const MANIFESTO: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="Ruitano" version="1.0.0.0" processorArchitecture="*"/>
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </requestedPrivileges></security></trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
    <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
  </application></compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
  </windowsSettings></application>
</assembly>
"#;
