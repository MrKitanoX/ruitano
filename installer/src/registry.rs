//! Registro do Windows sobre uma raiz qualquer: HKLM/HKCU de verdade ou, na simulação, uma colmeia
//! privada em arquivo (RegLoadAppKey), que não aparece no registro do sistema.
use crate::{Result, Why};
use std::path::Path;
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::*;

#[derive(Clone, Copy)]
pub struct Root(HKEY);
unsafe impl Send for Root {}
unsafe impl Sync for Root {}

#[derive(Clone, Debug, PartialEq)]
pub struct Value { pub name: String, pub ty: u32, pub data: Vec<u8> }
impl Value {
    pub fn text(name: &str, v: &str) -> Self { Self { name: name.into(), ty: REG_SZ.0, data: v.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect() } }
    pub fn number(name: &str, v: u32) -> Self { Self { name: name.into(), ty: REG_DWORD.0, data: v.to_le_bytes().into() } }
    pub fn as_text(&self) -> String {
        let w: Vec<u16> = self.data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
        String::from_utf16_lossy(&w)
    }
}

struct Key(HKEY);
impl Drop for Key { fn drop(&mut self) { unsafe { let _ = RegCloseKey(self.0); } } }

impl Root {
    pub const MACHINE: Root = Root(HKEY_LOCAL_MACHINE);
    pub const USER: Root = Root(HKEY_CURRENT_USER);

    /// Colmeia privada em arquivo; vive até o fim do processo.
    pub fn private(file: &Path) -> Result<Root> {
        let mut k = HKEY::default();
        unsafe { RegLoadAppKeyW(&HSTRING::from(file), &mut k, KEY_ALL_ACCESS.0, REG_PROCESS_APPKEY, None) }.ok().why("Registro simulado")?;
        Ok(Root(k))
    }

    fn open(&self, path: &str, access: REG_SAM_FLAGS) -> Option<Key> {
        let mut k = HKEY::default();
        (unsafe { RegOpenKeyExW(self.0, &HSTRING::from(path), None, access | KEY_WOW64_64KEY, &mut k) } == ERROR_SUCCESS).then_some(Key(k))
    }

    /// Todos os valores da chave; None se ela não existe.
    pub fn read(&self, path: &str) -> Option<Vec<Value>> {
        let k = self.open(path, KEY_READ)?;
        let mut all = Vec::new();
        for i in 0.. {
            let (mut name, mut n, mut data, mut len, mut ty) = ([0u16; 256], 256u32, vec![0u8; 16384], 16384u32, 0u32);
            let e = unsafe { RegEnumValueW(k.0, i, Some(PWSTR(name.as_mut_ptr())), &mut n, None, Some(&mut ty), Some(data.as_mut_ptr()), Some(&mut len)) };
            if e != ERROR_SUCCESS { break; }
            data.truncate(len as usize);
            all.push(Value { name: String::from_utf16_lossy(&name[..n as usize]), ty, data });
        }
        Some(all)
    }

    pub fn write(&self, path: &str, values: &[Value]) -> Result<()> {
        let mut k = HKEY::default();
        unsafe { RegCreateKeyExW(self.0, &HSTRING::from(path), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE | KEY_WOW64_64KEY, None, &mut k, None) }.ok().why("Não foi possível gravar no registro")?;
        let k = Key(k);
        for v in values {
            unsafe { RegSetValueExW(k.0, &HSTRING::from(&v.name), None, REG_VALUE_TYPE(v.ty), Some(&v.data)) }.ok().why("Não foi possível gravar no registro")?;
        }
        Ok(())
    }

    /// Apaga a chave. Falha se ela tiver subchaves: só removemos o que criamos.
    pub fn delete_key(&self, path: &str) -> Result<()> {
        let e = unsafe { RegDeleteKeyExW(self.0, &HSTRING::from(path), KEY_WOW64_64KEY.0, None) };
        if e == ERROR_FILE_NOT_FOUND { return Ok(()); }
        e.ok().why("Não foi possível limpar o registro")
    }

    pub fn delete_value(&self, path: &str, name: &str) {
        if let Some(k) = self.open(path, KEY_SET_VALUE) { unsafe { let _ = RegDeleteValueW(k.0, &HSTRING::from(name)); } }
    }
}
