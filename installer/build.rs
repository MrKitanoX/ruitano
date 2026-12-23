//! Embute o Ruitano.exe (obrigatório) e o pacote do driver (opcional), e monta os recursos do Windows
//! (ícone, versão, manifesto) sem depender do rc.exe.
use std::{env, fs, path::{Path, PathBuf}};

fn die(msg: &str) -> ! {
    // `cargo:warning` aparece em destaque mesmo sem -v.
    for l in msg.lines() { println!("cargo:warning={l}"); }
    eprintln!("\n{msg}\n");
    std::process::exit(1)
}

fn main() {
    for v in ["NITIDO_EXE", "NITIDO_DRIVER_DIR"] { println!("cargo:rerun-if-env-changed={v}"); }
    println!("cargo:rerun-if-changed=build.rs");
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());

    let exe = env::var_os("NITIDO_EXE").map(PathBuf::from).unwrap_or_else(|| root.join("../target/release/Ruitano.exe"));
    println!("cargo:rerun-if-changed={}", exe.display());
    let app = fs::read(&exe).unwrap_or_else(|e| die(&format!(
        "Ruitano.exe não encontrado em {} ({e}).\nCompile o RUITANO antes (cargo build --release) ou aponte o arquivo com a variável NITIDO_EXE.", exe.display())));
    if !is_pe_x64(&app) { die(&format!("{} não é um executável do Windows de 64 bits.", exe.display())); }

    let mut code = blob(&out, "APP", "Ruitano.exe", &app);
    let names = ["NitidoVirtualMic.sys", "NitidoVirtualMic.inf", "NitidoVirtualMic.cat"];
    match env::var_os("NITIDO_DRIVER_DIR").filter(|d| !d.is_empty()).map(PathBuf::from) {
        None => {
            println!("cargo:warning=Sem NITIDO_DRIVER_DIR: o instalador sai sem o microfone virtual.");
            code += "pub static DRIVER: &[Blob] = &[];\n";
        }
        Some(dir) => {
            let mut items = String::new();
            for (i, n) in names.iter().enumerate() {
                let p = dir.join(n);
                println!("cargo:rerun-if-changed={}", p.display());
                let b = fs::read(&p).unwrap_or_else(|e| die(&format!(
                    "Pacote do driver incompleto: {} ({e}).\nNITIDO_DRIVER_DIR precisa ter {}.", p.display(), names.join(", "))));
                let id = format!("DRV{i}");
                code += &blob(&out, &id, n, &b);
                items += &format!("{id}, ");
            }
            code += &format!("pub static DRIVER: &[Blob] = &[{items}];\n");
        }
    }
    fs::write(out.join("payload.rs"), code).unwrap();

    for (bin, level) in [("Ruitano-Setup", "requireAdministrator"), ("simulador", "asInvoker")] {
        if bin == "simulador" && env::var_os("CARGO_FEATURE_SIMULADOR").is_none() { continue; }
        let res = out.join(format!("{bin}.res"));
        fs::write(&res, resources(level)).unwrap();
        println!("cargo:rustc-link-arg-bin={bin}={}", res.display());
        println!("cargo:rustc-link-arg-bin={bin}=/MANIFEST:NO");
        // DLLs do sistema só de System32: um arquivo plantado na pasta de Downloads não é carregado.
        println!("cargo:rustc-link-arg-bin={bin}=/DEPENDENTLOADFLAG:0x800");
        // vcruntime estático (um Windows limpo não tem VCRUNTIME140.dll); a UCRT continua a do sistema.
        for l in ["/NODEFAULTLIB:msvcrt.lib", "/NODEFAULTLIB:vcruntime.lib", "/NODEFAULTLIB:libucrt.lib", "/DEFAULTLIB:libcmt.lib", "/DEFAULTLIB:libvcruntime.lib", "/DEFAULTLIB:ucrt.lib"] {
            println!("cargo:rustc-link-arg-bin={bin}={l}");
        }
    }
}

fn is_pe_x64(b: &[u8]) -> bool {
    let at = |o: usize, n: usize| b.get(o..o + n);
    if at(0, 2) != Some(b"MZ") { return false; }
    let Some(o) = at(0x3c, 4) else { return false };
    let o = u32::from_le_bytes(o.try_into().unwrap()) as usize;
    at(o, 6) == Some(b"PE\0\0\x64\x86")
}

fn blob(out: &Path, id: &str, name: &str, data: &[u8]) -> String {
    let p = out.join(format!("{id}.bin"));
    fs::write(&p, compress(data)).unwrap();
    format!("pub const {id}: Blob = Blob {{ name: {name:?}, size: {}, packed: include_bytes!({:?}) }};\n", data.len(), p)
}

/// LZMS pela API de compressão do próprio Windows: descompacta sem nenhuma dependência.
fn compress(data: &[u8]) -> Vec<u8> {
    use std::ffi::c_void;
    #[link(name = "cabinet")]
    extern "system" {
        fn CreateCompressor(alg: u32, alloc: *const c_void, h: *mut *mut c_void) -> i32;
        fn Compress(h: *mut c_void, data: *const u8, n: usize, out: *mut u8, cap: usize, used: *mut usize) -> i32;
        fn CloseCompressor(h: *mut c_void) -> i32;
    }
    unsafe {
        let mut h = std::ptr::null_mut();
        if CreateCompressor(5, std::ptr::null(), &mut h) == 0 { die("CreateCompressor falhou."); }
        let mut out = vec![0u8; data.len() + data.len() / 8 + 65536];
        let mut used = 0;
        if Compress(h, data.as_ptr(), data.len(), out.as_mut_ptr(), out.len(), &mut used) == 0 { die("Compress falhou."); }
        CloseCompressor(h);
        out.truncate(used);
        out
    }
}

// ---------------------------------------------------------------- recursos (.res)

fn entry(r: &mut Vec<u8>, ty: u16, id: u16, data: &[u8]) {
    r.extend((data.len() as u32).to_le_bytes());
    r.extend(32u32.to_le_bytes());
    for v in [0xFFFF, ty, 0xFFFF, id] { r.extend(v.to_le_bytes()); }
    r.extend(0u32.to_le_bytes());
    r.extend(0x1030u16.to_le_bytes());
    r.extend(0x0416u16.to_le_bytes()); // pt-BR
    r.extend([0; 8]);
    r.extend(data);
    while r.len() % 4 != 0 { r.push(0); }
}

fn resources(level: &str) -> Vec<u8> {
    let mut r = Vec::new();
    r.extend([0, 0, 0, 0, 32, 0, 0, 0, 0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0]);
    r.extend([0; 16]);
    let sizes = [16u32, 20, 24, 32, 48, 64, 128];
    let mut group = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    for (i, &s) in sizes.iter().enumerate() {
        let img = icon(s);
        entry(&mut r, 3, i as u16 + 1, &img);
        group.extend([s as u8, s as u8, 0, 0, 1, 0, 32, 0]);
        group.extend((img.len() as u32).to_le_bytes());
        group.extend((i as u16 + 1).to_le_bytes());
    }
    entry(&mut r, 14, 1, &group);
    entry(&mut r, 16, 1, &version());
    entry(&mut r, 24, 1, format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
<trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges><requestedExecutionLevel level="{level}" uiAccess="false"/></requestedPrivileges></security></trustInfo>
<compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application><supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/></application></compatibility>
<application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings><dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness><activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage><longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware></windowsSettings></application>
</assembly>"#).as_bytes());
    r
}

fn version() -> Vec<u8> {
    fn node(key: &str, text: bool, value: &[u8], vlen: usize, kids: &[Vec<u8>]) -> Vec<u8> {
        let mut b = vec![0, 0];
        b.extend((vlen as u16).to_le_bytes());
        b.extend((text as u16).to_le_bytes());
        b.extend(key.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        while b.len() % 4 != 0 { b.push(0); }
        b.extend(value);
        for k in kids { while b.len() % 4 != 0 { b.push(0); } b.extend(k); }
        let n = b.len() as u16;
        b[..2].copy_from_slice(&n.to_le_bytes());
        b
    }
    let ver = env::var("CARGO_PKG_VERSION").unwrap();
    let mut p = ver.split('.').map(|x| x.parse::<u32>().unwrap_or(0));
    let (a, b, c) = (p.next().unwrap_or(0), p.next().unwrap_or(0), p.next().unwrap_or(0));
    let mut fixed = Vec::new();
    for v in [0xFEEF04BDu32, 0x10000, a << 16 | b, c << 16, a << 16 | b, c << 16, 0x3F, 0, 0x40004, 1, 0, 0, 0] { fixed.extend(v.to_le_bytes()); }
    let s = |k: &str, v: &str| {
        let w: Vec<u8> = v.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        node(k, true, &w, w.len() / 2, &[])
    };
    let table = node("041604B0", true, &[], 0, &[s("CompanyName", "RUITANO"), s("FileDescription", "Instalador do RUITANO"), s("FileVersion", &ver),
        s("OriginalFilename", "Ruitano-Setup.exe"), s("ProductName", "RUITANO"), s("ProductVersion", &ver)]);
    let trans = node("VarFileInfo", true, &[], 0, &[node("Translation", false, &[0x16, 0x04, 0xB0, 0x04], 4, &[])]);
    node("VS_VERSION_INFO", false, &fixed, 52, &[node("StringFileInfo", true, &[], 0, &[table]), trans])
}

/// Quadrado amarelo com cinco barras de som em tinta. Mesma forma desenhada em `ui.rs`.
fn icon(size: u32) -> Vec<u8> {
    let n = size as usize;
    let mut b = Vec::new();
    for v in [40u32, size, size * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] { b.extend(v.to_le_bytes()); }
    let round = |x: f32, y: f32, l: f32, t: f32, r: f32, bt: f32, rad: f32| {
        let (dx, dy) = ((l + rad - x).max(x - (r - rad)).max(0.0), (t + rad - y).max(y - (bt - rad)).max(0.0));
        dx * dx + dy * dy <= rad * rad
    };
    const K: usize = 6;
    for y in (0..n).rev() {
        for x in 0..n {
            let (mut cov, mut ink) = (0, 0);
            for sy in 0..K { for sx in 0..K {
                let px = (x as f32 + (sx as f32 + 0.5) / K as f32) / size as f32;
                let py = (y as f32 + (sy as f32 + 0.5) / K as f32) / size as f32;
                if !round(px, py, 0.02, 0.02, 0.98, 0.98, 0.24) { continue; }
                cov += 1;
                for (i, h) in [0.10f32, 0.22, 0.31, 0.18, 0.08].iter().enumerate() {
                    let cx = 0.22 + 0.14 * i as f32;
                    if round(px, py, cx - 0.04, 0.5 - h, cx + 0.04, 0.5 + h, 0.04) { ink += 1; break; }
                }
            } }
            let mix = |bg: f32, fg: f32| if cov == 0 { 0 } else { (bg + (fg - bg) * ink as f32 / cov as f32).round() as u8 };
            b.extend([mix(26.0, 26.0), mix(209.0, 23.0), mix(255.0, 20.0), (cov * 255 / (K * K)) as u8]);
        }
    }
    b.extend(vec![0u8; (n + 31) / 32 * 4 * n]); // máscara AND vazia: vale o alfa
    b
}
