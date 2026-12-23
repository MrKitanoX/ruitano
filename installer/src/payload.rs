//! Arquivos embutidos na compilação (ver build.rs), comprimidos em LZMS.
use crate::{Error, Result};
use windows::Win32::Storage::Compression::*;

pub struct Blob { pub name: &'static str, pub size: usize, pub packed: &'static [u8] }
include!(concat!(env!("OUT_DIR"), "/payload.rs"));

impl Blob {
    pub fn unpack(&self) -> Result<Vec<u8>> { unpack(self.packed, self.size).ok_or_else(|| Error(format!("O instalador está danificado ({}). Baixe de novo.", self.name))) }
}

fn unpack(packed: &[u8], size: usize) -> Option<Vec<u8>> {
    unsafe {
        let mut h = DECOMPRESSOR_HANDLE::default();
        CreateDecompressor(COMPRESS_ALGORITHM_LZMS, None, &mut h).ok()?;
        let mut out = vec![0u8; size];
        let mut used = 0;
        let ok = Decompress(h, Some(packed.as_ptr() as _), packed.len(), Some(out.as_mut_ptr() as _), size, Some(&mut used));
        let _ = CloseDecompressor(h);
        (ok.is_ok() && used == size).then_some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn embutido_volta_inteiro() {
        let b = APP.unpack().unwrap();
        assert_eq!(b.len(), APP.size);
        assert_eq!(&b[..2], b"MZ");
    }
    #[test]
    fn instalador_danificado_e_recusado() {
        assert!(unpack(&APP.packed[..APP.packed.len() / 2], APP.size).is_none());
        let mut b = APP.packed.to_vec();
        for x in &mut b[..64] { *x ^= 0x5A; }
        assert!(unpack(&b, APP.size).is_none());
    }
}
