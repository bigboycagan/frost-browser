//! Sekme pencerenin disina cekilince imlecin yaninda duran kucuk etiket.
//! Arayuz pencere disina cizim yapamadigi icin Windows'un kendi penceresiyle cizilir; tiklamalari ve odagi almaz.

use std::cell::{Cell, RefCell};
use tauri::AppHandle;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::WindowsAndMessaging::*;

thread_local! {
    static WND: Cell<Option<HWND>> = const { Cell::new(None) };
    static TEXT: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
}
const W: i32 = 230;
const H: i32 = 36;

/// Some(baslik): goster, None: kaldir
pub fn set(app: &AppHandle, title: Option<String>) {
    let _ = app.run_on_main_thread(move || unsafe {
        if let Some(h) = WND.get() { let _ = DestroyWindow(h); }
        let Some(title) = title else { return };
        TEXT.with(|t| *t.borrow_mut() = title.chars().take(120).collect::<String>().encode_utf16().collect());
        let class = w!("FrostTabGhost");
        let wc = WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc); // ikinci kez kaydetmek zararsizca basarisiz olur
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let Ok(h) = CreateWindowExW(style, class, w!(""), WS_POPUP, p.x + 10, p.y + 12, W, H, None, None, None, None) else { return };
        WND.set(Some(h));
        let k = GetDpiForWindow(h).max(96) as i32;
        let (w, hh) = (W * k / 96, H * k / 96);
        let _ = SetWindowPos(h, None, 0, 0, w, hh, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        SetWindowRgn(h, Some(CreateRoundRectRgn(0, 0, w + 1, hh + 1, 18 * k / 96, 18 * k / 96)), false);
        let _ = SetLayeredWindowAttributes(h, COLORREF(0), 236, LWA_ALPHA);
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        SetTimer(Some(h), 1, 10, None);
    });
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            // Dugme birakildiysa (arayuz haber veremese bile) ekranda asili kalmaz
            if GetAsyncKeyState(VK_LBUTTON.0 as i32) >= 0 && GetAsyncKeyState(VK_RBUTTON.0 as i32) >= 0 { let _ = DestroyWindow(h); return LRESULT(0); }
            let mut p = POINT::default();
            if GetCursorPos(&mut p).is_ok() { let _ = SetWindowPos(h, Some(HWND_TOPMOST), p.x + 10, p.y + 12, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE); }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let mut r = RECT::default();
            let _ = GetClientRect(h, &mut r);
            let bg = CreateSolidBrush(COLORREF(0x002E2C2C));
            FillRect(dc, &r, bg);
            let _ = DeleteObject(bg.into());
            let k = GetDpiForWindow(h).max(96) as i32;
            let font = CreateFontW(-13 * k / 96, 0, 0, 0, 500, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
            let old = SelectObject(dc, font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0x00F0F0F0));
            r.left += 14 * k / 96; r.right -= 12 * k / 96;
            TEXT.with(|t| { DrawTextW(dc, &mut t.borrow().clone(), &mut r, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX); });
            SelectObject(dc, old);
            let _ = DeleteObject(font.into());
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        WM_NCDESTROY => { if WND.get() == Some(h) { WND.set(None); } DefWindowProcW(h, msg, wp, lp) }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}
