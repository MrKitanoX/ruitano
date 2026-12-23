//! Microfone virtual: confere a assinatura e só então cria o dispositivo Root e instala.
//! Nada aqui muda a política de assinatura do Windows: sem catálogo aceito, não instala.
use crate::{Error, Result, Why};
use std::path::Path;
use windows::core::{w, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Devices::{DeviceAndDriverInstallation::*, Properties::*};
use windows::Win32::Foundation::*;
use windows::Win32::Security::{Cryptography::Catalog::*, WinTrust::*};
use windows::Win32::Storage::FileSystem::*;

pub const HARDWARE_ID: &str = "Root\\NitidoVirtualMic";
pub const INF: &str = "NitidoVirtualMic.inf";
pub const SYS: &str = "NitidoVirtualMic.sys";
pub const CAT: &str = "NitidoVirtualMic.cat";

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Dispositivo criado e driver instalado.
    Ready { reboot: bool },
    /// Este instalador foi gerado sem o driver.
    NotIncluded,
    /// O Windows não aceita a assinatura (ou ela não existe).
    NotSigned(String),
    Failed(String),
}

// ---------------------------------------------------------------- assinatura

/// Confere se o Windows aceita o pacote: catálogo assinado para drivers e .inf e .sys idênticos aos assinados.
pub fn check_signature(inf: &Path, sys: &Path, cat: &Path) -> Result<()> {
    unsafe {
        // Falha aqui inclui o caso "assinado, mas não pela Microsoft" (ERROR_AUTHENTICODE_*), que o kernel recusaria.
        let mut info = SP_INF_SIGNER_INFO_V2_W { cbSize: size_of::<SP_INF_SIGNER_INFO_V2_W>() as u32, ..Default::default() };
        SetupVerifyInfFileW(&HSTRING::from(inf), None, &mut info).ok().map_err(|e| Error(match e.code() {
            c if c == hr(0xE0000241) || c == hr(0xE0000242) => "o catálogo não tem a assinatura da Microsoft exigida para drivers".into(),
            c => format!("o driver não tem uma assinatura que o Windows aceite (0x{:08X})", c.0),
        }))?;
    }
    verify_member(sys, cat)
}

const fn hr(c: u32) -> HRESULT { HRESULT(c as i32) }
fn clean(e: &windows::core::Error) -> String { let m = e.message(); if m.trim().is_empty() { format!("0x{:08X}", e.code().0) } else { m.trim().trim_end_matches('.').into() } }

/// WinVerifyTrust com a política de drivers: o arquivo precisa constar, com o mesmo hash, no catálogo.
fn verify_member(file: &Path, cat: &Path) -> Result<()> {
    unsafe {
        let f = CreateFileW(&HSTRING::from(file), GENERIC_READ.0, FILE_SHARE_READ, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None).why("não foi possível abrir o driver")?;
        let mut admin = 0isize;
        let mut result = Err(Error("o driver não confere com o catálogo assinado".into()));
        // O catálogo pode usar SHA-256 ou SHA-1.
        for alg in [w!("SHA256"), w!("SHA1")] {
            if CryptCATAdminAcquireContext2(&mut admin, None, alg, None, None).is_err() { continue; }
            let mut hash = [0u8; 64];
            let mut n = 64u32;
            if CryptCATAdminCalcHashFromFileHandle2(admin, f, &mut n, Some(hash.as_mut_ptr()), None).is_ok() {
                let tag: Vec<u16> = hash[..n as usize].iter().flat_map(|b| format!("{b:02X}").encode_utf16().collect::<Vec<_>>()).chain([0]).collect();
                let (cat, file) = (HSTRING::from(cat), HSTRING::from(file));
                let mut c = WINTRUST_CATALOG_INFO {
                    cbStruct: size_of::<WINTRUST_CATALOG_INFO>() as u32, pcwszCatalogFilePath: PCWSTR(cat.as_ptr()), pcwszMemberTag: PCWSTR(tag.as_ptr()),
                    pcwszMemberFilePath: PCWSTR(file.as_ptr()), hMemberFile: f, pbCalculatedFileHash: hash.as_mut_ptr(), cbCalculatedFileHash: n, hCatAdmin: admin, ..Default::default()
                };
                let mut d = WINTRUST_DATA {
                    cbStruct: size_of::<WINTRUST_DATA>() as u32, dwUIChoice: WTD_UI_NONE, fdwRevocationChecks: WTD_REVOKE_NONE, dwUnionChoice: WTD_CHOICE_CATALOG,
                    Anonymous: WINTRUST_DATA_0 { pCatalog: &mut c }, dwStateAction: WTD_STATEACTION_VERIFY, dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL, ..Default::default()
                };
                let mut policy = DRIVER_ACTION_VERIFY;
                let r = WinVerifyTrust(HWND(-1isize as _), &mut policy, &mut d as *mut _ as _);
                d.dwStateAction = WTD_STATEACTION_CLOSE;
                WinVerifyTrust(HWND(-1isize as _), &mut policy, &mut d as *mut _ as _);
                if r == 0 { result = Ok(()); }
            }
            let _ = CryptCATAdminReleaseContext(admin, 0);
            if result.is_ok() { break; }
        }
        let _ = CloseHandle(f);
        result
    }
}

// ---------------------------------------------------------------- dispositivo

struct Set(HDEVINFO);
impl Drop for Set { fn drop(&mut self) { unsafe { let _ = SetupDiDestroyDeviceInfoList(self.0); } } }

/// Procura o nosso dispositivo pelo hardware ID exato.
fn find() -> Option<(Set, SP_DEVINFO_DATA)> {
    unsafe {
        let set = Set(SetupDiGetClassDevsW(Some(&GUID_DEVCLASS_MEDIA), w!("ROOT"), None, SETUP_DI_GET_CLASS_DEVS_FLAGS(0)).ok()?);
        for i in 0.. {
            let mut d = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
            if SetupDiEnumDeviceInfo(set.0, i, &mut d).is_err() { break; }
            let mut b = [0u8; 2048];
            if SetupDiGetDeviceRegistryPropertyW(set.0, &d, SPDRP_HARDWAREID, None, Some(&mut b), None).is_ok() && multi_sz_has(&b, HARDWARE_ID) { return Some((set, d)); }
        }
        None
    }
}

fn multi_sz_has(b: &[u8], id: &str) -> bool {
    let w: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    w.split(|&c| c == 0).take_while(|s| !s.is_empty()).any(|s| String::from_utf16_lossy(s).eq_ignore_ascii_case(id))
}

/// Só chamar depois de `check_signature` e com o pacote numa pasta que só administradores alteram.
pub fn install(inf: &Path) -> Outcome {
    match unsafe { install_inner(inf) } {
        Ok(reboot) => Outcome::Ready { reboot },
        Err(e) => Outcome::Failed(e.0),
    }
}

unsafe fn install_inner(inf: &Path) -> Result<bool> {
    let created = match find() { Some(_) => None, None => Some(create()?) };
    let mut reboot = windows::core::BOOL(0);
    // Sem FORCE: um driver igual ou mais novo já instalado fica como está. NONINTERACTIVE falha em vez de perguntar.
    let r = UpdateDriverForPlugAndPlayDevicesW(None, &HSTRING::from(HARDWARE_ID), &HSTRING::from(inf), INSTALLFLAG_NONINTERACTIVE, Some(&mut reboot));
    match r {
        Ok(()) => Ok(reboot.as_bool()),
        Err(e) if created.is_none() && e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => Ok(false),
        Err(e) => {
            if let Some((set, d)) = &created { let _ = SetupDiCallClassInstaller(DIF_REMOVE, set.0, Some(d)); }
            Err(Error(format!("o Windows recusou o driver ({})", clean(&e))))
        }
    }
}

unsafe fn create() -> Result<(Set, SP_DEVINFO_DATA)> {
    let set = Set(SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_MEDIA), None).why("não foi possível criar o dispositivo")?);
    let mut d = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
    SetupDiCreateDeviceInfoW(set.0, w!("MEDIA"), &GUID_DEVCLASS_MEDIA, None, None, DICD_GENERATE_ID, Some(&mut d)).why("não foi possível criar o dispositivo")?;
    let id: Vec<u8> = HARDWARE_ID.encode_utf16().chain([0, 0]).flat_map(u16::to_le_bytes).collect();
    SetupDiSetDeviceRegistryPropertyW(set.0, &mut d, SPDRP_HARDWAREID, Some(&id)).why("não foi possível criar o dispositivo")?;
    SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set.0, Some(&d)).why("não foi possível registrar o dispositivo")?;
    Ok((set, d))
}

/// Remove o dispositivo e o pacote do driver. Devolve Ok(None) se não havia nada; Some(true) pede reinício.
pub fn remove() -> Result<Option<bool>> {
    let Some((set, d)) = find() else { return Ok(None) };
    unsafe {
        // Nome oemNN.inf deste dispositivo, para tirar o pacote certo do repositório de drivers.
        let (mut ty, mut b) = (DEVPROPTYPE(0), [0u8; 520]);
        let oem = SetupDiGetDevicePropertyW(set.0, &d, &DEVPKEY_Device_DriverInfPath, &mut ty, Some(&mut b), None, 0).is_ok().then(|| {
            let w: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
            String::from_utf16_lossy(&w)
        });
        let mut reboot = windows::core::BOOL(0);
        DiUninstallDevice(HWND::default(), set.0, &d, 0, Some(&mut reboot)).why("Não foi possível remover o microfone virtual")?;
        if let Some(oem) = oem.filter(|n| is_oem_inf(n)) { let _ = SetupUninstallOEMInfW(&HSTRING::from(oem), 0, None); }
        Ok(Some(reboot.as_bool()))
    }
}

/// Só "oem<números>.inf": nunca apagar um INF que veio com o Windows.
fn is_oem_inf(n: &str) -> bool {
    let n = n.to_ascii_lowercase();
    n.strip_prefix("oem").and_then(|r| r.strip_suffix(".inf")).is_some_and(|d| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit()))
}


#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn so_remove_inf_de_terceiros() {
        assert!(is_oem_inf("oem12.inf") && is_oem_inf("OEM3.INF"));
        for n in ["wdmaudio.inf", "oem.inf", "oem1x.inf", "..\\oem1.inf", ""] { assert!(!is_oem_inf(n), "{n}"); }
    }
    #[test]
    fn hardware_id_exato() {
        let b: Vec<u8> = "ROOT\\NitidoVirtualMic\0outro\0\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(multi_sz_has(&b, HARDWARE_ID) && multi_sz_has(&b, "OUTRO") && !multi_sz_has(&b, "Root\\Nitido"));
    }
    #[test]
    fn procurar_o_dispositivo_so_le() { let _ = find(); }
}
