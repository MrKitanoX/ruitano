//! A assinatura das versões publicadas: ECDSA P-256 pelo próprio Windows. Quem tomasse a conta do GitHub ainda assim não
//! conseguiria mandar um programa para quem já usa o RUITANO: falta a chave, que nunca sai do PC de quem publica.
use windows::Win32::Security::Cryptography::*;

/// As chaves que valem: a principal e a de reserva (se a principal se perder ou vazar). Só a parte pública, X e Y.
pub const KEYS: [&str; 2] = [
    "e12b069effb9f30f1309da1ef6eccf48b2577388a90fe443a648e8a637dbbe5d96d04bd0a72a2ea1a56fe413d6eda5aa0f4b19efe86f73a49c1a208dc96fd6e5",
    "6415cff87508ea9df326e4211e4945a16830c95b052b47cd85b234bd45e8c7b86132502989745eca43f7383ee1edb754c9421d814709edfa92e4a92b108b13db",
];
/// O arquivo publicado junto com os programas: uma assinatura em cada linha, em hexadecimal.
pub const FILE: &str = "Ruitano.assinatura";

/// O texto que se assina: a versão entra junto, então um programa antigo e verdadeiro não passa por novo.
pub fn text(version: &str, files: &[(&str, u64, &str)]) -> String {
    let mut s = format!("RUITANO {version}\n");
    for (name, size, sha) in files { s += &format!("{name} {size} {}\n", sha.to_ascii_lowercase()); }
    s
}
pub fn hex(b: &[u8]) -> String { b.iter().map(|b| format!("{b:02x}")).collect() }
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim().as_bytes();
    if s.len() % 2 != 0 { return None }
    s.chunks_exact(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect()
}
pub fn sha256(b: &[u8]) -> Option<[u8; 32]> {
    let mut h = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, b, &mut h) }.is_ok().then_some(h)
}

pub struct Key(BCRYPT_KEY_HANDLE);
impl Drop for Key { fn drop(&mut self) { unsafe { let _ = BCryptDestroyKey(self.0); } } }
impl Key {
    /// 64 bytes: só confere. 96 bytes (com a parte secreta): também assina.
    pub fn new(b: &[u8]) -> Option<Self> {
        let (kind, magic) = match b.len() { 64 => (BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_PUBLIC_P256_MAGIC), 96 => (BCRYPT_ECCPRIVATE_BLOB, BCRYPT_ECDSA_PRIVATE_P256_MAGIC), _ => return None };
        let blob = [&magic.to_le_bytes()[..], &32u32.to_le_bytes(), b].concat();
        let mut h = BCRYPT_KEY_HANDLE::default();
        unsafe { BCryptImportKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, None, kind, &mut h, &blob, 0) }.is_ok().then_some(Self(h))
    }
    /// Uma chave nova: X, Y e a parte secreta.
    pub fn random() -> Option<Vec<u8>> {
        let mut k = Self(BCRYPT_KEY_HANDLE::default());
        let (mut b, mut n) = (vec![0u8; 104], 0u32);
        unsafe {
            BCryptGenerateKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, &mut k.0, 256, 0).ok().ok()?;
            BCryptFinalizeKeyPair(k.0, 0).ok().ok()?;
            BCryptExportKey(k.0, None, BCRYPT_ECCPRIVATE_BLOB, Some(&mut b), &mut n, 0).ok().ok()?;
        }
        (n == 104).then(|| b.split_off(8))
    }
    pub fn sign(&self, msg: &[u8]) -> Option<[u8; 64]> {
        let (mut s, mut n) = ([0u8; 64], 0u32);
        unsafe { BCryptSignHash(self.0, None, &sha256(msg)?, Some(&mut s), &mut n, BCRYPT_FLAGS(0)) }.is_ok().then_some(s)
    }
    fn agrees(&self, msg: &[u8], sig: &[u8]) -> bool { sha256(msg).is_some_and(|h| sig.len() == 64 && unsafe { BCryptVerifySignature(self.0, None, &h, sig, BCRYPT_FLAGS(0)) }.is_ok()) }
}
/// Alguma linha de `file` é a assinatura deste texto por uma destas chaves?
pub fn genuine(msg: &str, file: &str, keys: &[&str]) -> bool {
    let sigs: Vec<Vec<u8>> = file.lines().take(8).filter_map(unhex).collect();
    keys.iter().filter_map(|k| Key::new(&unhex(k).filter(|b| b.len() == 64)?)).any(|k| sigs.iter().any(|s| k.agrees(msg.as_bytes(), s)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn so_vale_a_assinatura_certa() {
        let (a, b) = (Key::random().unwrap(), Key::random().unwrap());
        let (pa, pb) = (hex(&a[..64]), hex(&b[..64]));
        let t = |v: &str, sha: &str| text(v, &[("Ruitano.exe", 5, sha), ("Ruitano-Setup.exe", 6, "bb")]);
        let msg = t("1.2.3", "aa");
        let sig = hex(&Key::new(&a).unwrap().sign(msg.as_bytes()).unwrap());
        assert!(genuine(&msg, &sig, &[&pa]) && genuine(&msg, &format!("lixo\r\n{sig}\r\n"), &[&pb, &pa]), "principal ou reserva");
        assert!(!genuine(&msg, &sig, &[&pb]), "outra chave");
        assert!(!genuine(&t("1.2.4", "aa"), &sig, &[&pa]) && !genuine(&t("1.2.3", "ab"), &sig, &[&pa]), "outra versao ou outro arquivo");
        let mut bad = unhex(&sig).unwrap();
        bad[10] ^= 1;
        assert!(!genuine(&msg, &hex(&bad), &[&pa]) && !genuine(&msg, "", &[&pa]) && !genuine(&msg, &sig, &[]));
        assert!(Key::new(&unhex(&pa).unwrap()).unwrap().sign(b"x").is_none(), "a parte publica nao assina");
    }
    #[test]
    fn chaves_do_programa_sao_validas() {
        assert!(KEYS[0] != KEYS[1]);
        for k in KEYS { let b = unhex(k).unwrap(); assert!(b.len() == 64 && Key::new(&b).is_some()); }
    }
}
