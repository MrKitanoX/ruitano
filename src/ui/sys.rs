//! Pedacos de Windows que so a janela usa.
#[cfg(windows)]
mod imp {
    use super::super::raster::{Px, Raster};
    use windows::{
        core::{implement, w, BOOL, HSTRING, PCWSTR},
        Win32::{
            Foundation::{PROPERTYKEY, *},
            Graphics::{Dwm::*, Gdi::*},
            Media::Audio::*,
            System::{Com::*, DataExchange::*, Memory::*, Registry::*, Threading::*},
            UI::{Input::KeyboardAndMouse::*, Shell::ShellExecuteW, WindowsAndMessaging::*},
        },
    };

    /// Painel de som classico: so ele separa a saida padrao da de comunicacoes num clique.
    pub const SOUND_PANEL: &str = "mmsys.cpl";
    pub const RECORDING_PANEL: &str = "mmsys.cpl,,1";
    /// So aceita enderecos fixos do programa: `ms-settings:`, o painel de som e paginas https, nunca texto vindo de fora.
    pub fn open_settings(uri: &'static str) {
        if !uri.starts_with("ms-settings:") && !uri.starts_with("https://") && uri != SOUND_PANEL && uri != RECORDING_PANEL { return; }
        // o Shell pede uma thread COM do tipo STA; a da janela nao inicia o COM
        std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            // o painel de controle do sistema, e nao um arquivo de mesmo nome na pasta do programa
            if uri == SOUND_PANEL { ShellExecuteW(None, w!("open"), w!("control.exe"), w!("mmsys.cpl,,0"), PCWSTR::null(), SW_SHOWNORMAL); }
            else if uri == RECORDING_PANEL { ShellExecuteW(None, w!("open"), w!("control.exe"), w!("mmsys.cpl,,1"), PCWSTR::null(), SW_SHOWNORMAL); }
            else { ShellExecuteW(None, w!("open"), &HSTRING::from(uri), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL); }
            CoUninitialize();
        });
    }

    /// Grava um texto do programa na pasta temporaria e abre no Bloco de Notas.
    pub fn show_text(name: &str, text: &str) -> bool {
        let f = std::env::temp_dir().join(name);
        // com BOM, para os acentos sairem certos em qualquer versao
        if std::fs::write(&f, format!("\u{feff}{text}")).is_err() { return false; }
        std::process::Command::new(std::env::var_os("WINDIR").map_or("C:\\Windows".into(), std::path::PathBuf::from).join("System32").join("notepad.exe")).arg(f).spawn().is_ok()
    }

    /// Caixa "Abrir" do Windows. Bloqueia a thread: chamar fora da janela. Vazio = desistiu.
    pub fn pick_files(kind: super::Kind) -> Vec<std::path::PathBuf> {
        use super::Kind;
        use windows::Win32::UI::Shell::{Common::COMDLG_FILTERSPEC, *};
        unsafe {
            if CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_err() { return Vec::new(); }
            let r = (|| -> windows::core::Result<Vec<std::path::PathBuf>> {
                let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                let spec = |n, s| COMDLG_FILTERSPEC { pszName: n, pszSpec: s };
                let all = spec(w!("Todos os arquivos"), w!("*.*"));
                if kind == Kind::Copy { d.SetFileTypes(&[spec(w!("Cópia do RUITANO"), w!("*.copia")), all])?; }
                else if kind == Kind::Picture { d.SetFileTypes(&[spec(w!("Fotos"), w!("*.png;*.jpg;*.jpeg;*.jfif;*.webp;*.bmp;*.gif;*.tif;*.tiff;*.heic;*.avif;*.ico")), all])?; }
                else { d.SetFileTypes(&[spec(w!("Sons e vídeos"), w!("*.mp3;*.wav;*.m4a;*.aac;*.ogg;*.opus;*.oga;*.flac;*.wma;*.mp4;*.m4v;*.mov;*.wmv;*.avi;*.mkv;*.webm;*.3gp;*.amr;*.aif;*.aiff")), all])?; }
                d.SetTitle(match kind { Kind::Copy => w!("Escolha a cópia do RUITANO"), Kind::Picture => w!("Escolha uma foto"), Kind::Sound => w!("Escolha um ou mais sons") })?;
                d.SetOptions(FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | if kind == Kind::Sound { FOS_ALLOWMULTISELECT } else { FILEOPENDIALOGOPTIONS(0) })?;
                d.Show(main_window().map(|h| HWND(h as *mut _)))?;
                let v = d.GetResults()?;
                (0..v.GetCount()?).map(|i| {
                    let p = v.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                    let s = String::from_utf16_lossy(p.as_wide());
                    CoTaskMemFree(Some(p.0 as *const _));
                    Ok(s.into())
                }).collect()
            })().unwrap_or_default();
            CoUninitialize();
            r
        }
    }

    /// Caixa "Salvar como" para a copia de seguranca. Bloqueia a thread; `None` = desistiu.
    pub fn pick_save(name: &str) -> Option<std::path::PathBuf> {
        use windows::Win32::UI::Shell::{Common::COMDLG_FILTERSPEC, *};
        unsafe {
            if CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_err() { return None; }
            let r = (|| -> windows::core::Result<std::path::PathBuf> {
                let d: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
                d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("Cópia do RUITANO"), pszSpec: w!("*.copia") }])?;
                d.SetDefaultExtension(w!("copia"))?;
                d.SetFileName(&HSTRING::from(name))?;
                d.SetTitle(w!("Onde guardar a cópia"))?;
                d.SetOptions(FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT | FOS_PATHMUSTEXIST)?;
                d.Show(main_window().map(|h| HWND(h as *mut _)))?;
                let p = d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let s = String::from_utf16_lossy(p.as_wide());
                CoTaskMemFree(Some(p.0 as *const _));
                Ok(s.into())
            })().ok();
            CoUninitialize();
            r
        }
    }

    /// Teclas de atalho: modificadores (os do `RegisterHotKey`) << 16 | codigo da tecla.
    pub struct Keys([bool; 256]);
    pub enum Pressed { None, Cancel, Key(u32) }
    fn state(vk: usize) -> u16 { unsafe { GetAsyncKeyState(vk as i32) as u16 } }
    pub fn held(vk: usize) -> bool { state(vk) & 0x8000 != 0 }
    impl Keys {
        /// O que ja estava apertado nao conta.
        pub fn new() -> Self { Self(std::array::from_fn(|vk| state(vk) & 0x8000 != 0)) }
        /// Le o teclado direto: pega tambem F13 a F24 e o que o Stream Deck manda, que a janela nao recebe.
        pub fn poll(&mut self) -> Pressed {
            let mut mods = 0;
            for (vk, m) in [(0x12, 1), (0x11, 2), (0x10, 4), (0x5B, 8), (0x5C, 8)] { if state(vk) & 0x8000 != 0 { mods |= m; } }
            let mut got = Pressed::None;
            for vk in 8..255usize {
                if matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5) { continue; }
                let s = state(vk);
                // apertada agora, ou apertada e solta entre duas leituras
                let hit = s & 0x8001 != 0 && !self.0[vk];
                self.0[vk] = s & 0x8000 != 0;
                if hit && matches!(got, Pressed::None) { got = if vk == 0x1B && mods == 0 { Pressed::Cancel } else { Pressed::Key(mods << 16 | vk as u32) }; }
            }
            got
        }
    }
    /// Letra ou numero sem Ctrl, Alt ou Win deixaria de funcionar no PC inteiro.
    pub fn key_ok(k: u32) -> bool { k >> 16 & 0b1011 != 0 || matches!(k & 0xFFFF, 0x70..=0x87 | 0x60..=0x6F | 0xA6..=0xB7 | 0x13 | 0x91) }
    impl Keys {
        /// Uma tecla sozinha, ou um botao do mouse: para segurar enquanto fala. Vale tambem Ctrl, Alt e Shift, de cada lado.
        pub fn poll_one(&mut self) -> Pressed {
            let mut got = Pressed::None;
            for vk in (4..7).chain(8..255usize) {
                if matches!(vk, 0x10..=0x12 | 0x5B | 0x5C) { continue; }
                let s = state(vk);
                let hit = s & 0x8001 != 0 && !self.0[vk];
                self.0[vk] = s & 0x8000 != 0;
                // o AltGr aperta tambem o Ctrl esquerdo: vale o ultimo
                if hit { got = if vk == 0x1B { Pressed::Cancel } else { Pressed::Key(vk as u32) }; }
            }
            got
        }
    }
    /// Ninguem mais usa? Registra e solta.
    pub fn key_free(k: u32) -> bool {
        unsafe {
            let ok = RegisterHotKey(None, 0x7001, HOT_KEY_MODIFIERS(k >> 16), k & 0xFFFF).is_ok();
            if ok { let _ = UnregisterHotKey(None, 0x7001); }
            ok
        }
    }
    pub fn key_name(k: u32) -> String {
        let mut s = String::new();
        for (m, n) in [(8, "Win + "), (2, "Ctrl + "), (1, "Alt + "), (4, "Shift + ")] { if k >> 16 & m != 0 { s += n; } }
        let vk = k & 0xFFFF;
        let fixed = [(0x04, "Mouse do meio"), (0x05, "Mouse lateral 1"), (0x06, "Mouse lateral 2"), (0xA0, "Shift esquerdo"), (0xA1, "Shift direito"), (0xA2, "Ctrl esquerdo"), (0xA3, "Ctrl direito"), (0xA4, "Alt esquerdo"), (0xA5, "Alt direito"), (0x08, "Backspace"), (0x09, "Tab"), (0x0D, "Enter"), (0x13, "Pause"), (0x14, "Caps Lock"), (0x1B, "Esc"), (0x20, "Espaço"), (0x21, "Page Up"), (0x22, "Page Down"), (0x23, "End"), (0x24, "Home"),
            (0x25, "Esquerda"), (0x26, "Cima"), (0x27, "Direita"), (0x28, "Baixo"), (0x2C, "Print Screen"), (0x2D, "Insert"), (0x2E, "Delete"), (0x5D, "Menu"), (0x6A, "Num *"), (0x6B, "Num +"), (0x6C, "Num ."), (0x6D, "Num -"), (0x6E, "Num ,"), (0x6F, "Num /"),
            (0x90, "Num Lock"), (0x91, "Scroll Lock"), (0xAD, "Mudo do Windows"), (0xAE, "Volume -"), (0xAF, "Volume +"), (0xB0, "Próxima faixa"), (0xB1, "Faixa anterior"), (0xB2, "Parar mídia"), (0xB3, "Tocar/Pausar")];
        match vk {
            0x70..=0x87 => s += &format!("F{}", vk - 0x6F),
            0x60..=0x69 => s += &format!("Num {}", vk - 0x60),
            0x30..=0x39 | 0x41..=0x5A => s.push(vk as u8 as char),
            _ => if let Some(f) = fixed.iter().find(|f| f.0 == vk) { s += f.1 } else {
                // sinais: o que a tecla escreve neste teclado
                match char::from_u32(unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_CHAR) } & 0xFFFF).filter(|c| !c.is_control()) { Some(c) => s.extend(c.to_uppercase()), None => s += &format!("Tecla {vk}") }
            },
        }
        s
    }

    /// Copia o bitmap (ou so uma area dele) para a janela.
    pub fn present(h: isize, r: &Raster, area: Option<Px>) {
        if h == 0 || r.buf.len() != (r.w * r.h) as usize || r.buf.is_empty() { return; }
        let a = area.unwrap_or(Px { x0: 0, y0: 0, x1: r.w, y1: r.h });
        // so as linhas da area: o bitmap descrito comeca nela
        let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: r.w, biHeight: -(a.y1 - a.y0), biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let (w, n) = ((a.x1 - a.x0) as u32, (a.y1 - a.y0) as u32);
        let from = &r.buf[(a.y0 * r.w) as usize..(a.y1 * r.w) as usize];
        unsafe {
            let h = Some(HWND(h as *mut _));
            let dc = GetDC(h);
            if dc.is_invalid() { return; }
            SetDIBitsToDevice(dc, a.x0, a.y0, w, n, a.x0, 0, 0, n, from.as_ptr() as *const _, &bi, DIB_RGB_COLORS);
            ReleaseDC(h, dc);
        }
    }

    pub fn icon_sizes() -> (u32, u32) { unsafe { (GetSystemMetrics(SM_CXSMICON) as u32, GetSystemMetrics(SM_CXICON) as u32) } }

    /// Rede de seguranca ao fechar: passado o prazo, encerra o processo de qualquer jeito.
    pub fn exit_within(t: std::time::Duration) {
        std::thread::spawn(move || { std::thread::sleep(t); unsafe { let _ = TerminateProcess(GetCurrentProcess(), 0); } });
    }

    /// Uma linha so: os campos daqui sao de nome, busca e codigo.
    pub fn paste_text() -> String {
        unsafe {
            if OpenClipboard(main_window().map(|h| HWND(h as *mut _))).is_err() { return String::new(); }
            let s = GetClipboardData(13).ok().and_then(|h| {
                let g = HGLOBAL(h.0);
                let p = GlobalLock(g) as *const u16;
                if p.is_null() { return None; }
                let v = std::slice::from_raw_parts(p, (GlobalSize(g) / 2).min(4096));
                let s = String::from_utf16_lossy(v.split(|c| *c == 0).next().unwrap_or(&[]));
                let _ = GlobalUnlock(g);
                Some(s)
            }).unwrap_or_default();
            let _ = CloseClipboard();
            s.split(['\r', '\n']).next().unwrap_or("").trim().to_string()
        }
    }

    pub fn copy_text(text: &str) -> bool {
        let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
        unsafe {
            if OpenClipboard(main_window().map(|h| HWND(h as *mut _))).is_err() { return false; }
            let ok = (|| {
                EmptyClipboard().ok()?;
                let h = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2).ok()?;
                let p = GlobalLock(h) as *mut u16;
                if p.is_null() { let _ = GlobalFree(Some(h)); return None; }
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                let _ = GlobalUnlock(h);
                // depois do SetClipboardData a memoria e do Windows; so liberamos se ele recusar
                if SetClipboardData(13, Some(HANDLE(h.0))).is_err() { let _ = GlobalFree(Some(h)); return None; }
                Some(())
            })().is_some();
            let _ = CloseClipboard();
            ok
        }
    }

    unsafe extern "system" fn pick(h: HWND, out: LPARAM) -> BOOL {
        let (pid, slot) = unsafe { &mut *(out.0 as *mut (u32, isize)) };
        let mut p = 0;
        let mut t = [0u16; 32];
        unsafe {
            GetWindowThreadProcessId(h, Some(&mut p));
            if p != *pid { return true.into(); }
            // o retorno pode passar do tamanho do buffer (visto na pratica)
            let n = (GetWindowTextW(h, &mut t).max(0) as usize).min(t.len());
            if String::from_utf16_lossy(&t[..n]) == super::super::TITLE { *slot = h.0 as isize; return false.into(); }
        }
        true.into()
    }
    fn window_of(pid: u32) -> Option<isize> {
        let mut st = (pid, 0isize);
        unsafe { let _ = EnumWindows(Some(pick), LPARAM(&mut st as *mut _ as isize)); }
        (st.1 != 0).then_some(st.1)
    }
    pub fn main_window() -> Option<isize> { window_of(std::process::id()) }

    /// true se esta e a primeira janela; senao traz a existente para a frente.
    pub fn single_window(ui_alive: u32) -> bool {
        unsafe {
            let name = HSTRING::from(crate::shared::object_name("NitidoUi"));
            let h = CreateMutexW(None, false, &name);
            let dup = GetLastError() == ERROR_ALREADY_EXISTS;
            std::mem::forget(h); // vive ate o fim do processo
            if dup && ui_alive > 1 {
                if let Some(w) = window_of(ui_alive - 1) {
                    let w = HWND(w as *mut _);
                    if IsIconic(w).as_bool() { let _ = ShowWindow(w, SW_RESTORE); }
                    let _ = SetForegroundWindow(w);
                }
            }
            !dup
        }
    }

    /// Alguma parte da janela aparece na tela? Amostra pontos: barato e sem falar com outros processos.
    pub fn is_visible(h: isize) -> bool {
        let h = HWND(h as *mut _);
        unsafe {
            if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() { return false; }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
            if cloaked != 0 { return false; } // outra area de trabalho virtual
            let mut r = RECT::default();
            if GetWindowRect(h, &mut r).is_err() { return true; }
            for iy in 0..7 {
                for ix in 0..5 {
                    let p = POINT { x: r.left + 12 + (r.right - r.left - 24) * ix / 4, y: r.top + 12 + (r.bottom - r.top - 24) * iy / 6 };
                    let w = WindowFromPoint(p);
                    if w == h || (!w.is_invalid() && GetAncestor(w, GA_ROOT) == h) { return true; }
                }
            }
            false
        }
    }
    /// Se o monitor da janela sumiu e ela ficou fora de todos, traz de volta.
    pub fn rescue(h: isize) {
        let w = HWND(h as *mut _);
        unsafe {
            if !IsWindowVisible(w).as_bool() || IsIconic(w).as_bool() || !MonitorFromWindow(w, MONITOR_DEFAULTTONULL).is_invalid() { return; }
        }
        if let Some((a, r)) = work_area(h) { move_to(h, a[0] + (a[2] - a[0] - (r[2] - r[0])) / 2, a[1] + ((a[3] - a[1] - (r[3] - r[1])) / 2).max(0)); }
    }
    pub fn is_foreground(h: isize) -> bool { unsafe { GetForegroundWindow().0 as isize == h } }

    /// Pinta a barra de titulo com a cor do topo da janela (Windows 11; nos outros nao faz nada).
    pub fn paint_titlebar(h: isize, bg: [u8; 3], fg: [u8; 3], dark: bool) {
        let c = |v: [u8; 3]| COLORREF(v[0] as u32 | (v[1] as u32) << 8 | (v[2] as u32) << 16);
        let h = HWND(h as *mut _);
        unsafe {
            let d = BOOL::from(dark);
            let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &d as *const _ as *const _, 4);
            let _ = DwmSetWindowAttribute(h, DWMWA_CAPTION_COLOR, &c(bg) as *const _ as *const _, 4);
            let _ = DwmSetWindowAttribute(h, DWMWA_TEXT_COLOR, &c(fg) as *const _ as *const _, 4);
        }
    }

    /// Area util do monitor da janela e o retangulo externo dela, em pixels: (l, t, r, b).
    pub fn work_area(h: isize) -> Option<([i32; 4], [i32; 4])> {
        let h = HWND(h as *mut _);
        unsafe {
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let mut r = RECT::default();
            GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi).ok().ok()?;
            GetWindowRect(h, &mut r).ok()?;
            Some(([mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom], [r.left, r.top, r.right, r.bottom]))
        }
    }
    pub fn move_to(h: isize, x: i32, y: i32) {
        unsafe { let _ = SetWindowPos(HWND(h as *mut _), None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE); }
    }

    #[implement(IMMNotificationClient)]
    struct Devices(Box<dyn Fn() + Send + Sync>);
    impl IMMNotificationClient_Impl for Devices_Impl {
        fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> { (self.0)(); Ok(()) }
        fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> { (self.0)(); Ok(()) }
        fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> { (self.0)(); Ok(()) }
        fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> windows::core::Result<()> { (self.0)(); Ok(()) }
        fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> { Ok(()) }
    }
    /// Chama `f` (de outra thread) quando um aparelho de som entra, sai ou vira o padrao. Vale ate o fim do processo.
    pub fn watch_devices(f: impl Fn() + Send + Sync + 'static) -> bool {
        unsafe {
            let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return false };
            let cb: IMMNotificationClient = Devices(Box::new(f)).into();
            let ok = en.RegisterEndpointNotificationCallback(&cb).is_ok();
            std::mem::forget((en, cb));
            ok
        }
    }

    pub fn com_init() { unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); } }

    /// Privacidade > Microfone negada para o PC, para o usuario ou para apps de area de trabalho.
    pub fn mic_blocked() -> bool {
        let deny = |root: HKEY, key: PCWSTR| unsafe {
            let mut b = [0u16; 16];
            let mut n = 32u32;
            RegGetValueW(root, key, w!("Value"), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as *mut _), Some(&mut n)).is_ok()
                && String::from_utf16_lossy(&b).starts_with("Deny")
        };
        const K: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone");
        const D: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone\\NonPackaged");
        deny(HKEY_LOCAL_MACHINE, K) || deny(HKEY_CURRENT_USER, K) || deny(HKEY_CURRENT_USER, D)
    }
}
#[cfg(not(windows))]
mod imp {
    use super::super::raster::{Px, Raster};
    pub fn present(_: isize, _: &Raster, _: Option<Px>) {}
    pub fn exit_within(_: std::time::Duration) {}
    pub const SOUND_PANEL: &str = "mmsys.cpl";
    pub const RECORDING_PANEL: &str = "mmsys.cpl,,1";
    pub fn open_settings(_: &'static str) {}
    pub fn copy_text(_: &str) -> bool { false }
    pub fn paste_text() -> String { String::new() }
    pub fn held(_: usize) -> bool { false }
    pub fn show_text(_: &str, _: &str) -> bool { false }
    pub fn pick_files(_: super::Kind) -> Vec<std::path::PathBuf> { Vec::new() }
    pub fn pick_save(_: &str) -> Option<std::path::PathBuf> { None }
    pub struct Keys;
    pub enum Pressed { None, Cancel, Key(u32) }
    impl Keys { pub fn new() -> Self { Self } pub fn poll(&mut self) -> Pressed { Pressed::None } pub fn poll_one(&mut self) -> Pressed { Pressed::None } }
    pub fn key_ok(_: u32) -> bool { true }
    pub fn key_free(_: u32) -> bool { true }
    pub fn key_name(k: u32) -> String { format!("Tecla {k}") }
    pub fn main_window() -> Option<isize> { None }
    pub fn single_window(_: u32) -> bool { true }
    pub fn is_visible(_: isize) -> bool { true }
    pub fn rescue(_: isize) {}
    pub fn is_foreground(_: isize) -> bool { true }
    pub fn paint_titlebar(_: isize, _: [u8; 3], _: [u8; 3], _: bool) {}
    pub fn work_area(_: isize) -> Option<([i32; 4], [i32; 4])> { None }
    pub fn move_to(_: isize, _: i32, _: i32) {}
    pub fn watch_devices(_: impl Fn() + Send + Sync + 'static) -> bool { false }
    pub fn com_init() {}
    pub fn mic_blocked() -> bool { false }
}
pub use imp::*;
/// O que a caixa "Abrir" procura.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind { Sound, Picture, Copy }
