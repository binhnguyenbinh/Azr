//! Quick Look: press Space on a file in Explorer (or on the desktop) to preview
//! it. Images are decoded through the same WIC path the icon pack uses; text is
//! painted with GDI. PDF and video are not previewed yet.
use std::cell::Cell;
use std::path::{Path, PathBuf};

use windows::core::{w, Interface};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush, DeleteDC,
    DeleteObject, DrawTextW, FillRect, GetDC, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    StretchBlt, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FIXED_PITCH,
    FW_NORMAL, HDC, OUT_DEFAULT_PRECIS, SRCCOPY, TRANSPARENT, DT_CENTER, DT_LEFT,
    DT_NOPREFIX, DT_TOP, DT_WORDBREAK, GetMonitorInfoW, MonitorFromWindow, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, DEFAULT_QUALITY, BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_ESCAPE, VK_SPACE,
};
use windows::Win32::UI::Shell::{
    IShellFolderViewDual, IShellWindows, IWebBrowser2, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};

const CLASS: windows::core::PCWSTR = w!("AzrQuickLook");
const BG: u32 = 0x0014_1416; // COLORREF is BGR
const WM_LOOK_SHOW: u32 = WM_APP + 80;
const WM_LOOK_HIDE: u32 = WM_APP + 81;

/// Cross-thread: the selection worker posts to the window the UI thread owns.
static WIN: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

thread_local! {
    static HOOK: Cell<Option<HHOOK>> = const { Cell::new(None) };
}

fn win() -> HWND {
    HWND(WIN.load(std::sync::atomic::Ordering::Relaxed) as *mut _)
}

struct Look {
    path: PathBuf,
    image: Option<Vec<u8>>,
    image_size: (u32, u32),
    text: Option<String>,
}

/// Written by the worker that resolves the Explorer selection, read by the paint
/// on the UI thread, so it cannot be thread-local.
static SHOWN: std::sync::Mutex<Option<Look>> = std::sync::Mutex::new(None);

pub fn init() -> windows_core::Result<()> {
    unsafe {
        let hi: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = CLASS;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: hi,
            lpszClassName: class,
            ..Default::default()
        });
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class,
            w!("Quick Look"),
            WS_POPUP,
            0,
            0,
            800,
            600,
            None,
            None,
            Some(hi),
            None,
        )?;
        WIN.store(hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), Some(hi), 0);
        match hook {
            Ok(h) => {
                azr_platform::log::line("quicklook", "hook terpasang");
                HOOK.set(Some(h))
            }
            Err(e) => azr_platform::log::line("quicklook", &format!("hook gagal: {e}")),
        }
    }
    Ok(())
}

pub fn is_open() -> bool {
    unsafe { IsWindowVisible(win()).as_bool() }
}

pub fn close() {
    let hwnd = win();
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    *SHOWN.lock().unwrap() = None;
}

/// Ask Explorer for the file the user has focused, then show the preview.
fn open_from(hwnd: HWND) {
    let hw = hwnd.0 as isize;
    std::thread::spawn(move || {
        let Some(path) = selected_file(hw) else {
            azr_platform::log::line("quicklook", "tidak ada berkas terpilih");
            return;
        };
        azr_platform::log::line("quicklook", &format!("pratinjau {}", path.display()));
        let look = build(path);
        *SHOWN.lock().unwrap() = Some(look);
        let hwnd = win();
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_LOOK_SHOW, WPARAM(0), LPARAM(0));
        }
    });
}

/// The shell window whose HWND matches `hwnd` exposes its focused item.
fn selected_file(hwnd: isize) -> Option<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let shell: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
        let n = shell.Count().ok()?;
        for i in 0..n {
            let v = windows::Win32::System::Variant::VARIANT::from(i);
            let Ok(d) = shell.Item(&v) else { continue };
            let Ok(wb) = d.cast::<IWebBrowser2>() else {
                continue;
            };
            if wb.HWND().map(|h| h.0 as isize).unwrap_or(-1) != hwnd {
                continue;
            }
            let Ok(doc) = wb.Document() else { continue };
            let Ok(view) = doc.cast::<IShellFolderViewDual>() else {
                continue;
            };
            if let Ok(items) = view.SelectedItems() {
                if items.Count().unwrap_or(0) == 1 {
                    if let Ok(item) = items.Item(&windows::Win32::System::Variant::VARIANT::from(0)) {
                        if let Ok(p) = item.Path() {
                            return Some(PathBuf::from(p.to_string()));
                        }
                    }
                }
            }
            if let Ok(item) = view.FocusedItem() {
                if let Ok(p) = item.Path() {
                    return Some(PathBuf::from(p.to_string()));
                }
            }
        }
    }
    None
}

fn build(path: PathBuf) -> Look {
    let mut look = Look {
        path,
        image: None,
        image_size: (0, 0),
        text: None,
    };
    let ext = look
        .path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    const IMAGES: [&str; 8] = ["png", "jpg", "jpeg", "gif", "bmp", "webp", "ico", "tif"];
    if IMAGES.contains(&ext.as_str()) {
        if let Some(b) = azr_platform::wic::decode_file_fit(&look.path.to_string_lossy(), 1600) {
            look.image_size = (b.w, b.h);
            // GDI has no alpha blend here, so the alpha is burnt into a dark card
            // once instead of on every repaint.
            let mut px = b.bgra;
            for p in px.chunks_exact_mut(4) {
                let a = p[3] as u16;
                let bg = [0x16u16, 0x14, 0x14];
                for i in 0..3 {
                    p[i] = ((p[i] as u16 * a + bg[i] * (255 - a)) / 255) as u8;
                }
                p[3] = 255;
            }
            look.image = Some(px);
        }
        return look;
    }
    const TEXT: [&str; 12] = [
        "txt", "md", "rs", "toml", "json", "js", "ts", "py", "ps1", "cfg", "log", "css",
    ];
    let small = std::fs::metadata(&look.path).map(|m| m.len()).unwrap_or(u64::MAX) < 512 * 1024;
    if TEXT.contains(&ext.as_str()) || (ext.is_empty() && small) {
        if let Ok(bytes) = std::fs::read(&look.path) {
            if !bytes.contains(&0) {
                look.text = Some(String::from_utf8_lossy(&bytes).to_string());
            }
        }
    }
    look
}

fn place(hwnd: HWND) {
    unsafe {
        let mut r = RECT::default();
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut r as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        let screen = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(screen, &mut info).as_bool() {
            r = info.rcWork;
        }
        let w = ((r.right - r.left) as f32 * 0.62) as i32;
        let h = ((r.bottom - r.top) as f32 * 0.72) as i32;
        let x = r.left + (r.right - r.left - w) / 2;
        let y = r.top + (r.bottom - r.top - h) / 2;
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            w,
            h,
            SWP_SHOWWINDOW | SWP_NOACTIVATE,
        );
    }
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let (w, h) = (rc.right, rc.bottom);
        let hdc = GetDC(Some(hwnd));
        let mem = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        let old = SelectObject(mem, bmp.into());
        let brush = CreateSolidBrush(COLORREF(BG));
        FillRect(mem, &rc, brush);
        let _ = DeleteObject(brush.into());

        {
            let guard = SHOWN.lock().unwrap();
            let Some(look) = guard.as_ref() else {
                return;
            };
            if let (Some(pixels), (iw, ih)) = (&look.image, look.image_size) {
                if iw > 0 && ih > 0 {
                    let scale = f32::min(w as f32 / iw as f32, h as f32 / ih as f32).min(1.0);
                    let dw = (iw as f32 * scale) as i32;
                    let dh = (ih as f32 * scale) as i32;
                    draw_bgra(mem, pixels, iw as i32, ih as i32, (w - dw) / 2, (h - dh) / 2, dw, dh);
                }
            } else if let Some(text) = &look.text {
                let font = CreateFontW(
                    14,
                    0,
                    0,
                    0,
                    FW_NORMAL.0 as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    DEFAULT_QUALITY,
                    DEFAULT_PITCH.0 as u32 | FIXED_PITCH.0 as u32,
                    w!("Consolas"),
                );
                let of = SelectObject(mem, font.into());
                let _ = SetBkMode(mem, TRANSPARENT);
                let _ = SetTextColor(mem, COLORREF(0x00E6_E6E6));
                let mut area = RECT {
                    left: 24,
                    top: 20,
                    right: w - 24,
                    bottom: h - 20,
                };
                let mut wide: Vec<u16> = text.encode_utf16().collect();
                DrawTextW(mem, &mut wide, &mut area, DT_LEFT | DT_TOP | DT_WORDBREAK | DT_NOPREFIX);
                let _ = SelectObject(mem, of);
                let _ = DeleteObject(font.into());
            } else {
                let mut area = RECT {
                    left: 0,
                    top: h / 2 - 20,
                    right: w,
                    bottom: h / 2 + 20,
                };
                let name = look
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let mut wide: Vec<u16> = format!("{name}\n{}", tr("Preview not available"))
                    .encode_utf16()
                    .collect();
                let _ = SetBkMode(mem, TRANSPARENT);
                let _ = SetTextColor(mem, COLORREF(0x00C8_C8C8));
                DrawTextW(
                    mem,
                    &mut wide,
                    &mut area,
                    DT_CENTER | DT_TOP | DT_NOPREFIX,
                );
            }
        }

        let _ = BitBlt(hdc, 0, 0, w, h, Some(mem), 0, 0, SRCCOPY);
        let _ = SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(Some(hwnd), hdc);
    }
}

fn tr(key: &'static str) -> String {
    crate::prefs::tr(key).to_string()
}

/// GDI has no premultiplied-alpha source path that survives a plain BitBlt, so
/// the decoded BGRA is painted over a dark card with `StretchBlt` from a DIB
/// section instead of `AlphaBlend`.
#[allow(clippy::too_many_arguments)]
fn draw_bgra(hdc: HDC, pixels: &[u8], iw: i32, ih: i32, x: i32, y: i32, dw: i32, dh: i32) {
    use windows::Win32::Graphics::Gdi::{
        CreateDIBSection, SetStretchBltMode, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
        HALFTONE,
    };
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: iw,
                biHeight: -ih,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(dib) = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            return;
        };
        if !bits.is_null() {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
            let mem = CreateCompatibleDC(Some(hdc));
            let old = SelectObject(mem, dib.into());
            let _ = SetStretchBltMode(hdc, HALFTONE);
            let _ = StretchBlt(hdc, x, y, dw, dh, Some(mem), 0, 0, iw, ih, SRCCOPY);
            let _ = SelectObject(mem, old);
            let _ = DeleteDC(mem);
        }
        let _ = DeleteObject(dib.into());
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_LOOK_SHOW => {

            place(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, true);
            LRESULT(0)
        }
        WM_LOOK_HIDE => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            *SHOWN.lock().unwrap() = None;
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            paint(hwnd);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_LBUTTONDOWN => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            *SHOWN.lock().unwrap() = None;
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn explorer_class(class: &str) -> bool {
    matches!(class, "CabinetWClass" | "ExploreWClass" | "Progman" | "WorkerW")
}

unsafe extern "system" fn key_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 {
        let key = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        let up = matches!(wp.0 as u32, WM_KEYUP | WM_SYSKEYUP);
        if !up && key.vkCode == VK_SPACE.0 as u32 {
            let ctrl_alt = GetAsyncKeyState(0x11) < 0 || GetAsyncKeyState(0x12) < 0;
            if !ctrl_alt {
                if is_open() {
                    let hwnd = win();
                    let _ = PostMessageW(Some(hwnd), WM_LOOK_HIDE, WPARAM(0), LPARAM(0));
                    return LRESULT(1);
                }
                let fg = GetForegroundWindow();
                if !fg.0.is_null() {
                    let mut buf = [0u16; 64];
                    let n = GetClassNameW(fg, &mut buf);
                    let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
                    if explorer_class(&class) {
                        open_from(fg);
                        return LRESULT(1);
                    }
                }
            }
        }
        if !up && is_open() && (key.vkCode == VK_ESCAPE.0 as u32 || key.vkCode == 0x51) {
            let hwnd = win();
            let _ = PostMessageW(Some(hwnd), WM_LOOK_HIDE, WPARAM(0), LPARAM(0));
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wp, lp)
}
