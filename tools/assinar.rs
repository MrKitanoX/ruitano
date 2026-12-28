//! Para quem publica. `cargo run --example assinar -- criar <arquivo.chave>` faz uma chave nova e mostra a parte pública.
//! `... -- assinar <arquivo.chave> <versão> <pasta>` assina Ruitano.exe e Ruitano-Setup.exe e grava Ruitano.assinatura.
//! O arquivo .chave é segredo: nunca vai para o GitHub.
#[cfg(windows)]
fn main() -> Result<(), String> {
    use nitido::platform::assinatura::*;
    use std::path::Path;
    let a: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = a.iter().map(String::as_str).collect();
    match a[..] {
        ["criar", to] => {
            let k = Key::random().ok_or("o Windows não criou a chave")?;
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(to).map_err(|e| format!("{to}: {e}"))?;
            std::io::Write::write_all(&mut f, hex(&k).as_bytes()).map_err(|e| e.to_string())?;
            println!("{}", hex(&k[..64]));
        }
        ["assinar", key, version, dir] => {
            let secret = unhex(&std::fs::read_to_string(key).map_err(|e| format!("{key}: {e}"))?).filter(|k| k.len() == 96).ok_or("chave estragada")?;
            if !KEYS.contains(&hex(&secret[..64]).as_str()) { return Err("esta chave não é nenhuma das duas que o programa aceita".into()) }
            let names = ["Ruitano.exe", "Ruitano-Setup.exe"];
            let mut v = vec![];
            for n in names { let b = std::fs::read(Path::new(dir).join(n)).map_err(|e| format!("{n}: {e}"))?; v.push((n, b.len() as u64, hex(&sha256(&b).ok_or("falhou o SHA-256")?))); }
            let files: Vec<_> = v.iter().map(|(n, s, h)| (*n, *s, h.as_str())).collect();
            let msg = text(version, &files);
            let sig = hex(&Key::new(&secret).and_then(|k| k.sign(msg.as_bytes())).ok_or("não assinou")?);
            if !genuine(&msg, &sig, &KEYS) { return Err("a assinatura não confere".into()) }
            std::fs::write(Path::new(dir).join(FILE), format!("{sig}\n")).map_err(|e| e.to_string())?;
            print!("{msg}assinado e conferido\n");
        }
        _ => return Err("uso: criar <arquivo.chave> | assinar <arquivo.chave> <versão> <pasta>".into()),
    }
    Ok(())
}
#[cfg(not(windows))]
fn main() {}
