//! O aviso que aparece no canto da tela por um instante: mudo, voz ligada, troca de perfil. Não recebe clique nem foco,
//! e por isso não tira ninguém do jogo. Em tela cheia exclusiva o Windows não deixa nenhuma janela por cima.
use crate::shared::object_name;
use std::cell::{Cell, RefCell};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::{Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE}, Gdi::*};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Cor da bolinha: (vermelho, verde, azul).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mood { Off, On, Info }
const SHOW: u32 = 1_400;
struct Face { text: String, mood: Mood, dpi: u32 }
pub struct Toast { hwnd: Cell<HWND>, face: RefCell<Option<Face>> }

fn font(px: i32) -> HFONT { unsafe { CreateFontW(-px, 0, 0, 0, 600, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI")) } }
const fn rgb(r: u32, g: u32, b: u32) -> COLORREF { COLORREF(r | g << 8 | b << 16) }
const BACK: COLORREF = rgb(0x1F, 0x1A, 0x27);

impl Toast {
    pub fn new() -> Self { Self { hwnd: Default::default(), face: Default::default() } }
    fn window(&self) -> Option<HWND> {
        if !self.hwnd.get().is_invalid() { return Some(self.hwnd.get()) }
        unsafe {
            let class = HSTRING::from(object_name("RuitanoAviso").replace('\\', "."));
            let inst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: PCWSTR(class.as_ptr()), ..Default::default() });
            let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
            let h = CreateWindowExW(ex, &class, None, WS_POPUP, 0, 0, 10, 10, None, None, Some(inst), None).ok()?;
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), 240, LWA_ALPHA);
            let round = 2u32;
            let _ = DwmSetWindowAttribute(h, DWMWINDOWATTRIBUTE(33), &round as *const _ as _, 4); // cantos redondos (Windows 11)
            SetWindowLongPtrW(h, GWLP_USERDATA, self as *const Self as isize);
            self.hwnd.set(h);
            Some(h)
        }
    }
    /// O endereço de `self` não pode mudar depois da primeira chamada.
    pub fn show(&self, text: &str, mood: Mood) {
        let Some(h) = self.window() else { return };
        unsafe {
            let front = GetForegroundWindow();
            let m = MonitorFromWindow(front, MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if !GetMonitorInfoW(m, &mut mi).as_bool() { return }
            let (mut dpi, mut y) = (96, 96);
            let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dpi, &mut y);
            let px = |v: i32| v * dpi as i32 / 96;
            let mut t: Vec<u16> = text.encode_utf16().take(60).collect();
            let mut r = RECT::default();
            let dc = GetDC(Some(h));
            let f = font(px(17));
            let old = SelectObject(dc, f.into());
            DrawTextW(dc, &mut t, &mut r, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(dc, old);
            let _ = DeleteObject(f.into());
            ReleaseDC(Some(h), dc);
            self.face.replace(Some(Face { text: text.into(), mood, dpi }));
            let (w, tall) = (r.right + px(62), px(48));
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), mi.rcWork.right - w - px(24), mi.rcWork.top + px(24), w, tall, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = InvalidateRect(Some(h), None, false);
            let _ = UpdateWindow(h);
            SetTimer(Some(h), 1, SHOW, None);
        }
    }
    unsafe fn paint(&self, h: HWND) {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(h, &mut ps);
        if let Some(f) = &*self.face.borrow() {
            let px = |v: i32| v * f.dpi as i32 / 96;
            let mut r = RECT::default();
            let _ = GetClientRect(h, &mut r);
            let back = CreateSolidBrush(BACK);
            FillRect(dc, &r, back);
            let dot = CreateSolidBrush(match f.mood { Mood::Off => rgb(0xFF, 0x5A, 0x4A), Mood::On => rgb(0x5F, 0xE0, 0x8C), Mood::Info => rgb(0xB4, 0x8C, 0xFF) });
            let (ob, op) = (SelectObject(dc, dot.into()), SelectObject(dc, GetStockObject(NULL_PEN)));
            let (x, y, d) = (px(20), r.bottom / 2, px(6));
            let _ = Ellipse(dc, x - d, y - d, x + d + 1, y + d + 1);
            let font = font(px(17));
            let of = SelectObject(dc, font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, rgb(0xF0, 0xED, 0xF5));
            r.left = px(38);
            let mut t: Vec<u16> = f.text.encode_utf16().take(60).collect();
            DrawTextW(dc, &mut t, &mut r, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
            for o in [ob, op, of] { SelectObject(dc, o); }
            for o in [HGDIOBJ::from(back), dot.into(), font.into()] { let _ = DeleteObject(o); }
        }
        let _ = EndPaint(h, &ps);
    }
}
impl Drop for Toast {
    fn drop(&mut self) { let h = self.hwnd.get(); if !h.is_invalid() { unsafe { SetWindowLongPtrW(h, GWLP_USERDATA, 0); let _ = DestroyWindow(h); } } }
}
unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let t = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Toast;
    if t.is_null() { return DefWindowProcW(h, msg, wp, lp) }
    match msg {
        WM_PAINT => { (*t).paint(h); LRESULT(0) }
        WM_TIMER => { let _ = KillTimer(Some(h), 1); let _ = ShowWindow(h, SW_HIDE); LRESULT(0) }
        WM_NCHITTEST => LRESULT(-1), // HTTRANSPARENT
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    /// Aparece sem tomar o foco, do tamanho do texto, e some sozinho.
    #[test]
    #[ignore = "mostra um aviso na tela por um instante"]
    fn aparece_e_some() {
        let t = Toast::new();
        let front = unsafe { GetForegroundWindow() };
        t.show("Microfone mudo", Mood::Off);
        let h = t.hwnd.get();
        let mut a = RECT::default();
        unsafe {
            GetWindowRect(h, &mut a).unwrap();
            assert!(IsWindowVisible(h).as_bool() && GetForegroundWindow() == front);
            t.show("Perfil de um nome bem mais comprido", Mood::Info);
            let mut b = RECT::default();
            GetWindowRect(h, &mut b).unwrap();
            assert!(b.right - b.left > a.right - a.left && b.right == a.right);
            let mut m = MSG::default();
            let t0 = std::time::Instant::now();
            while t0.elapsed().as_millis() < SHOW as u128 + 400 { while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&m); } std::thread::sleep(std::time::Duration::from_millis(10)); }
            assert!(!IsWindowVisible(h).as_bool());
        }
    }
}
