//! Windows 命名互斥：保证同一会话只运行一个 AutoTappo。

use std::sync::atomic::{AtomicIsize, Ordering};

const ERROR_ALREADY_EXISTS: u32 = 183;
const EVENT_MODIFY_STATE: u32 = 0x0002;
const SYNCHRONIZE: u32 = 0x0010_0000;
const INFINITE: u32 = 0xFFFF_FFFF;
const ACTIVATE_EVENT_NAME: &str = "Local\\AutoTappo-activate";

static ACTIVATE_EVENT: AtomicIsize = AtomicIsize::new(0);
const MB_OK: u32 = 0x0000_0000;
const MB_ICONINFORMATION: u32 = 0x0000_0040;
const MB_SETFOREGROUND: u32 = 0x0001_0000;

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(
        attrs: *const std::ffi::c_void,
        initial_owner: i32,
        name: *const u16,
    ) -> isize;
    fn GetLastError() -> u32;
    fn CloseHandle(handle: isize) -> i32;
    fn CreateEventW(
        attrs: *const std::ffi::c_void,
        manual_reset: i32,
        initial_state: i32,
        name: *const u16,
    ) -> isize;
    fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> isize;
    fn SetEvent(handle: isize) -> i32;
    fn WaitForSingleObject(handle: isize, milliseconds: u32) -> u32;
    fn MessageBoxW(
        hwnd: isize,
        text: *const u16,
        caption: *const u16,
        flags: u32,
    ) -> i32;
}

fn wide(value: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn signal_existing() -> bool {
    let name = wide(ACTIVATE_EVENT_NAME);
    let event = unsafe {
        OpenEventW(EVENT_MODIFY_STATE | SYNCHRONIZE, 0, name.as_ptr())
    };
    if event == 0 {
        return false;
    }
    let ok = unsafe { SetEvent(event) != 0 };
    let _ = unsafe { CloseHandle(event) };
    ok
}

/// 在第一个实例中等待“二次启动”信号，并在主线程显示/重建窗口。
pub fn start_activation_listener<F>(on_activate: F)
where
    F: Fn() + Send + 'static,
{
    let handle = ACTIVATE_EVENT.load(Ordering::SeqCst);
    if handle == 0 {
        return;
    }
    std::thread::spawn(move || loop {
        let result = unsafe { WaitForSingleObject(handle, INFINITE) };
        if result != 0 {
            continue;
        }
        crate::logging::info("app", "收到二次启动激活信号");
        on_activate();
    });
}

/// 只允许一个 AutoTappo 实例。
/// 第二个实例直接退出，避免两个 arrange worker 用不同模式轮流覆盖同一房间。
pub fn acquire(show_message: bool) -> bool {
    let name = wide("Local\\AutoTappo-single-instance");
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle == 0 {
        // 创建失败时失败开放，避免因权限等异常导致程序完全打不开
        return true;
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe { CloseHandle(handle) };
        let signaled = if show_message { signal_existing() } else { false };
        if show_message && !signaled {
            let text = wide("AutoTappo 已在运行，请从系统托盘打开。");
            let caption = wide("AutoTappo");
            unsafe {
                MessageBoxW(
                    0,
                    text.as_ptr(),
                    caption.as_ptr(),
                    MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
                );
            }
        }
        crate::logging::info("app", format!("已有实例，激活信号 sent={signaled}"));
        return false;
    }
    let event_name = wide(ACTIVATE_EVENT_NAME);
    let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, event_name.as_ptr()) };
    if event != 0 {
        ACTIVATE_EVENT.store(event, Ordering::SeqCst);
        crate::logging::info("app", "已创建单实例激活事件");
    } else {
        crate::logging::warn("app", "创建单实例激活事件失败，二次启动将只提示");
    }
    // 成功持有命名互斥量；句柄保持到进程退出，不在这里关闭
    true
}
