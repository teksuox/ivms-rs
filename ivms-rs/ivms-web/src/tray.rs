//! Icono en la bandeja de notificaciones de Windows.
//!
//! La aplicación es un proceso sin ventana de consola (subsistema
//! `windows`): vive aquí, junto al reloj. Un clic izquierdo abre el panel
//! en el navegador; el clic derecho muestra «Abrir panel» y «Salir».
//! No se emiten avisos del sistema: esto es solo el ancla visible del
//! programa para que no estorbe en la barra de tareas.

use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{POINT, HWND};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NOTIFYICONDATAW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, LoadImageW, PostQuitMessage, RegisterClassExW,
    SetForegroundWindow, TrackPopupMenu, TranslateMessage, IMAGE_ICON, LR_DEFAULTSIZE, MF_DISABLED,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON,
    WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSEXW,
};

/// Mensaje privado que la bandeja envía a la ventana oculta.
const TRAY_MSG: u32 = 0x8001; // WM_APP + 1
const ID_OPEN: usize = 1001;
const ID_EXIT: usize = 1002;
const CLASS_NAME: &str = "ivms-web-tray";

static PANEL_URL: OnceLock<String> = OnceLock::new();
/// Texto que distingue la instancia (p. ej. «PRUEBAS · puerto 8100»).
static PANEL_LABEL: OnceLock<String> = OnceLock::new();

fn panel_label() -> &'static str {
    PANEL_LABEL.get().map(String::as_str).unwrap_or("ivms-web")
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn open_panel() {
    if let Some(url) = PANEL_URL.get() {
        crate::open_browser(url);
    }
}

fn show_menu(hwnd: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let header = wide(panel_label());
        let open_label = wide("Abrir panel");
        let exit_label = wide("Salir");
        // Cabecera deshabilitada: identifica la instancia si hay varias.
        AppendMenuW(
            menu,
            MF_STRING | MF_DISABLED | MF_GRAYED,
            0,
            header.as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, ID_OPEN, open_label.as_ptr());
        AppendMenuW(menu, MF_STRING, ID_EXIT, exit_label.as_ptr());

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        // Sin esto el menú puede no cerrarse al hacer clic fuera.
        SetForegroundWindow(hwnd);
        TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        DestroyMenu(menu);
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    match msg {
        TRAY_MSG => {
            // El mensaje del ratón va en la palabra baja de `lparam`.
            match (lparam & 0xFFFF) as u32 {
                WM_LBUTTONUP => open_panel(),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            match wparam & 0xFFFF {
                x if x == ID_OPEN => open_panel(),
                x if x == ID_EXIT => {
                    DestroyWindow(hwnd);
                }
                _ => {}
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Crea la ventana oculta con su icono y procesa el bucle de mensajes
/// hasta que el usuario elige «Salir» en el menú de la bandeja.
pub fn run(url: &str, label: &str) {
    let _ = PANEL_URL.set(url.to_string());
    let _ = PANEL_LABEL.set(label.to_string());

    unsafe {
        let hinst = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(
            std::ptr::null(),
        );
        let class_name = wide(CLASS_NAME);
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.style = 0;
        wc.lpfnWndProc = Some(window_proc);
        wc.hInstance = hinst;
        wc.lpszClassName = class_name.as_ptr();
        if RegisterClassExW(&wc) == 0 {
            // Sin bandeja el servidor sigue vivo solo; no se sale por error.
            loop {
                std::thread::park();
            }
        }

        let title = wide(panel_label());
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            -3isize as HWND, // HWND_MESSAGE: ventana sin pantalla
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            loop {
                std::thread::park();
            }
        }

        // El mismo `.ico` incrustado en el EXE (recurso 1), a 16x16.
        let icon = LoadImageW(
            hinst,
            1usize as *const u16,
            IMAGE_ICON,
            16,
            16,
            LR_DEFAULTSIZE,
        ) as windows_sys::Win32::UI::WindowsAndMessaging::HICON;

        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = TRAY_MSG;
        nid.hIcon = icon;
        let tip = format!("{} — clic para abrir el panel", panel_label());
        for (i, u) in tip.encode_utf16().enumerate().take(127) {
            nid.szTip[i] = u;
        }
        Shell_NotifyIconW(NIM_ADD, &nid);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}
