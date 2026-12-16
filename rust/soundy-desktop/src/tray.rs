//! Pure-Win32 System Tray integration (`Shell_NotifyIconW`) with a no-op
//! fallback on non-Windows hosts.

#[cfg(not(target_os = "windows"))]
use std::sync::mpsc;
use std::sync::mpsc::Receiver;
use eframe::egui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    Open,
    NextScene,
    Panic,
    Quit,
}

pub struct TrayHandle {
    rx: Receiver<TrayCommand>,
    #[cfg(target_os = "windows")]
    hwnd: std::sync::Arc<std::sync::atomic::AtomicIsize>,
    #[cfg(target_os = "windows")]
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TrayHandle {
    #[cfg(target_os = "windows")]
    pub fn spawn(ctx: egui::Context) -> Self {
        win::spawn(ctx)
    }

    #[cfg(not(target_os = "windows"))]
    pub fn spawn(_ctx: egui::Context) -> Self {
        let (_tx, rx) = mpsc::channel();
        Self { rx }
    }

    pub fn try_recv(&self) -> Option<TrayCommand> {
        self.rx.try_recv().ok()
    }

    #[cfg(target_os = "windows")]
    pub fn shutdown(&mut self) {
        let hwnd = self.hwnd.load(std::sync::atomic::Ordering::SeqCst);
        if hwnd != 0 {
            unsafe { win::PostMessageW(hwnd, win::WM_QUIT_TRAY, 0, 0) };
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }

    #[cfg(not(target_os = "windows"))]
    pub fn shutdown(&mut self) {}
}

#[cfg(target_os = "windows")]
impl Drop for TrayHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(target_os = "windows")]
mod win {
    use std::ffi::c_void;
    use std::ptr::null;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::mpsc::{self, Sender};
    use std::sync::Arc;

    use eframe::egui;

    use super::{TrayCommand, TrayHandle};

    pub const WM_USER: u32 = 0x0400;
    pub const WM_TRAYICON: u32 = WM_USER + 42;
    pub const WM_QUIT_TRAY: u32 = WM_USER + 43;

    const WM_DESTROY: u32 = 0x0002;
    const WM_COMMAND: u32 = 0x0111;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_LBUTTONDBLCLK: u32 = 0x0203;
    const WM_RBUTTONUP: u32 = 0x0205;

    const NIM_ADD: u32 = 0x00000000;
    const NIM_DELETE: u32 = 0x00000002;
    const NIF_MESSAGE: u32 = 0x00000001;
    const NIF_ICON: u32 = 0x00000002;
    const NIF_TIP: u32 = 0x00000004;

    const MF_STRING: u32 = 0x00000000;
    const MF_SEPARATOR: u32 = 0x00000800;
    const TPM_RIGHTALIGN: u32 = 0x0008;
    const TPM_BOTTOMALIGN: u32 = 0x0020;
    const TPM_RETURNCMD: u32 = 0x0100;

    const GWLP_USERDATA: i32 = -21;
    const IDI_APPLICATION: *const u16 = 32512 as *const u16;
    const HWND_MESSAGE: isize = -3;

    const CMD_OPEN: usize = 1001;
    const CMD_NEXT_SCENE: usize = 1002;
    const CMD_PANIC: usize = 1003;
    const CMD_QUIT: usize = 1004;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: isize,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
        lprivate: u32,
    }

    #[repr(C)]
    struct WndClassExW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: extern "system" fn(isize, u32, usize, isize) -> isize,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: isize,
        h_icon: isize,
        h_cursor: isize,
        hbr_background: isize,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: isize,
    }

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct NotifyIconDataW {
        cb_size: u32,
        hwnd: isize,
        u_id: u32,
        u_flags: u32,
        u_callback_message: u32,
        h_icon: isize,
        sz_tip: [u16; 128],
        dw_state: u32,
        dw_state_mask: u32,
        sz_info: [u16; 256],
        u_timeout_or_version: u32,
        sz_info_title: [u16; 64],
        dw_info_flags: u32,
        guid_item: Guid,
        h_balloon_icon: isize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> isize;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(unnamed_param1: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: u32,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            hwnd_parent: isize,
            h_menu: isize,
            h_instance: isize,
            lp_param: *const c_void,
        ) -> isize;
        fn DefWindowProcW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn DestroyWindow(hwnd: isize) -> i32;
        fn GetMessageW(lp_msg: *mut Msg, hwnd: isize, min: u32, max: u32) -> i32;
        fn TranslateMessage(lp_msg: *const Msg) -> i32;
        fn DispatchMessageW(lp_msg: *const Msg) -> isize;
        pub fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn PostQuitMessage(exit_code: i32);
        fn SetWindowLongPtrW(hwnd: isize, n_index: i32, dw_new_long: isize) -> isize;
        fn GetWindowLongPtrW(hwnd: isize, n_index: i32) -> isize;
        fn LoadIconW(h_instance: isize, lp_icon_name: *const u16) -> isize;
        fn CreatePopupMenu() -> isize;
        fn AppendMenuW(h_menu: isize, u_flags: u32, u_id_new_item: usize, lp_new_item: *const u16) -> i32;
        fn DestroyMenu(h_menu: isize) -> i32;
        fn TrackPopupMenu(
            h_menu: isize,
            u_flags: u32,
            x: i32,
            y: i32,
            n_reserved: i32,
            hwnd: isize,
            prc_rect: *const c_void,
        ) -> i32;
        fn GetCursorPos(lp_point: *mut Point) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(dw_message: u32, lp_data: *const NotifyIconDataW) -> i32;
    }

    struct TrayState {
        tx: Sender<TrayCommand>,
        ctx: egui::Context,
    }

    fn utf16_z(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn send_cmd(state: &TrayState, cmd: TrayCommand) {
        let _ = state.tx.send(cmd);
        state.ctx.request_repaint();
    }

    extern "system" fn wnd_proc(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize {
        unsafe {
            if msg == WM_QUIT_TRAY {
                DestroyWindow(hwnd);
                return 0;
            }
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayState;
            if !ptr.is_null() {
                let state = &*ptr;
                match msg {
                    WM_TRAYICON => {
                        let ev = (lparam as u32) & 0xFFFF;
                        if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                            send_cmd(state, TrayCommand::Open);
                            return 0;
                        }
                        if ev == WM_RBUTTONUP {
                            let hmenu = CreatePopupMenu();
                            if hmenu != 0 {
                                let s_open = utf16_z("Open Soundy");
                                let s_next = utf16_z("Next Scene");
                                let s_panic = utf16_z("Panic (Fade Out All)");
                                let s_quit = utf16_z("Quit");
                                AppendMenuW(hmenu, MF_STRING, CMD_OPEN, s_open.as_ptr());
                                AppendMenuW(hmenu, MF_STRING, CMD_NEXT_SCENE, s_next.as_ptr());
                                AppendMenuW(hmenu, MF_STRING, CMD_PANIC, s_panic.as_ptr());
                                AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
                                AppendMenuW(hmenu, MF_STRING, CMD_QUIT, s_quit.as_ptr());

                                let mut pt = Point { x: 0, y: 0 };
                                GetCursorPos(&mut pt);
                                SetForegroundWindow(hwnd);
                                let chosen = TrackPopupMenu(
                                    hmenu,
                                    TPM_RIGHTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                                    pt.x,
                                    pt.y,
                                    0,
                                    hwnd,
                                    null(),
                                );
                                DestroyMenu(hmenu);
                                match chosen as usize {
                                    CMD_OPEN => send_cmd(state, TrayCommand::Open),
                                    CMD_NEXT_SCENE => send_cmd(state, TrayCommand::NextScene),
                                    CMD_PANIC => send_cmd(state, TrayCommand::Panic),
                                    CMD_QUIT => send_cmd(state, TrayCommand::Quit),
                                    _ => {}
                                }
                            }
                            return 0;
                        }
                    }
                    WM_COMMAND => {
                        match wparam & 0xFFFF {
                            CMD_OPEN => send_cmd(state, TrayCommand::Open),
                            CMD_NEXT_SCENE => send_cmd(state, TrayCommand::NextScene),
                            CMD_PANIC => send_cmd(state, TrayCommand::Panic),
                            CMD_QUIT => send_cmd(state, TrayCommand::Quit),
                            _ => {}
                        }
                        return 0;
                    }
                    WM_DESTROY => {
                        PostQuitMessage(0);
                        return 0;
                    }
                    _ => {}
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }

    pub fn spawn(ctx: egui::Context) -> TrayHandle {
        let (tx, rx) = mpsc::channel();
        let hwnd_slot = Arc::new(AtomicIsize::new(0));
        let hwnd_clone = hwnd_slot.clone();

        let thread = std::thread::Builder::new()
            .name("soundy-tray".to_string())
            .spawn(move || unsafe {
                let h_instance = GetModuleHandleW(null());
                let cls_name = utf16_z("SoundyTrayWindowClass");
                let win_name = utf16_z("SoundyTray");
                let wc = WndClassExW {
                    cb_size: std::mem::size_of::<WndClassExW>() as u32,
                    style: 0,
                    lpfn_wnd_proc: wnd_proc,
                    cb_cls_extra: 0,
                    cb_wnd_extra: 0,
                    h_instance,
                    h_icon: 0,
                    h_cursor: 0,
                    hbr_background: 0,
                    lpsz_menu_name: null(),
                    lpsz_class_name: cls_name.as_ptr(),
                    h_icon_sm: 0,
                };
                RegisterClassExW(&wc);
                let hwnd = CreateWindowExW(
                    0,
                    cls_name.as_ptr(),
                    win_name.as_ptr(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    0,
                    h_instance,
                    null(),
                );
                if hwnd == 0 {
                    return;
                }
                let state = Box::new(TrayState { tx, ctx });
                let state_ptr = Box::into_raw(state);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
                hwnd_clone.store(hwnd, Ordering::SeqCst);

                let mut icon = LoadIconW(h_instance, 1usize as *const u16);
                if icon == 0 {
                    icon = LoadIconW(0, IDI_APPLICATION);
                }
                let mut nid = NotifyIconDataW {
                    cb_size: std::mem::size_of::<NotifyIconDataW>() as u32,
                    hwnd,
                    u_id: 1,
                    u_flags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                    u_callback_message: WM_TRAYICON,
                    h_icon: icon,
                    sz_tip: [0; 128],
                    dw_state: 0,
                    dw_state_mask: 0,
                    sz_info: [0; 256],
                    u_timeout_or_version: 0,
                    sz_info_title: [0; 64],
                    dw_info_flags: 0,
                    guid_item: Guid {
                        data1: 0,
                        data2: 0,
                        data3: 0,
                        data4: [0; 8],
                    },
                    h_balloon_icon: 0,
                };
                let tip: Vec<u16> = "Soundy Soundboard".encode_utf16().collect();
                let copy_len = tip.len().min(127);
                nid.sz_tip[..copy_len].copy_from_slice(&tip[..copy_len]);
                Shell_NotifyIconW(NIM_ADD, &nid);

                let mut msg = Msg {
                    hwnd: 0,
                    message: 0,
                    wparam: 0,
                    lparam: 0,
                    time: 0,
                    pt: Point { x: 0, y: 0 },
                    lprivate: 0,
                };
                while GetMessageW(&mut msg, 0, 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                Shell_NotifyIconW(NIM_DELETE, &nid);
                hwnd_clone.store(0, Ordering::SeqCst);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(state_ptr));
            })
            .ok();

        TrayHandle {
            rx,
            hwnd: hwnd_slot,
            thread,
        }
    }
}
