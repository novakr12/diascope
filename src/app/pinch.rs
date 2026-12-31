use iced::Point;
use iced::futures::channel::mpsc::UnboundedReceiver;
use iced::window::Window;

pub type Pinches = UnboundedReceiver<(f32, Point)>;

#[cfg(not(target_os = "windows"))]
pub fn listen(_window: &dyn Window) -> Option<Pinches> {
    None
}

#[cfg(target_os = "windows")]
pub fn listen(window: &dyn Window) -> Option<Pinches> {
    use iced::window::raw_window_handle::RawWindowHandle;

    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => touchpad::listen(handle.hwnd.get() as _),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
mod touchpad {
    use iced::Point;
    use iced::futures::channel::mpsc::{UnboundedSender, unbounded};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::System::SystemServices::MK_CONTROL;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{WM_MOUSEWHEEL, WM_NCDESTROY};

    const WHEEL_NOTCH: i16 = 120;
    const LISTENER: usize = 1;

    type Sender = UnboundedSender<(f32, Point)>;

    pub fn listen(window: HWND) -> Option<super::Pinches> {
        let (sender, pinches) = unbounded();
        let sender: *mut Sender = Box::into_raw(Box::new(sender));
        let is_listening =
            unsafe { SetWindowSubclass(window, Some(on_message), LISTENER, sender as usize) };
        if is_listening == 0 {
            drop(unsafe { Box::from_raw(sender) });
            return None;
        }
        Some(pinches)
    }

    // Windows reports touchpad pinches as WM_MOUSEWHEEL with MK_CONTROL set; distinguish them
    // from real Ctrl+wheel by checking whether Ctrl is physically held on a whole 120-unit notch.
    pub fn factor_of(wparam: WPARAM, is_control_held: bool) -> Option<f32> {
        let distance = (wparam >> 16) as i16;
        let has_control = wparam & MK_CONTROL as usize != 0;
        let is_wheel = is_control_held && distance % WHEEL_NOTCH == 0;
        (has_control && !is_wheel).then(|| (f32::from(distance) / f32::from(WHEEL_NOTCH)).exp())
    }

    unsafe extern "system" fn on_message(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _listener: usize,
        sender: usize,
    ) -> LRESULT {
        let sender = sender as *mut Sender;
        if message == WM_MOUSEWHEEL {
            let is_control_held = unsafe { GetKeyState(i32::from(VK_CONTROL)) } < 0;
            if let Some(factor) = factor_of(wparam, is_control_held) {
                let mut at = POINT {
                    x: i32::from(lparam as i16),
                    y: i32::from((lparam >> 16) as i16),
                };
                unsafe { ScreenToClient(window, &mut at) };
                let at = Point::new(at.x as f32, at.y as f32);
                let _ = unsafe { &*sender }.unbounded_send((factor, at));
                return 0;
            }
        }
        if message == WM_NCDESTROY {
            unsafe { RemoveWindowSubclass(window, Some(on_message), LISTENER) };
            drop(unsafe { Box::from_raw(sender) });
        }
        unsafe { DefSubclassProc(window, message, wparam, lparam) }
    }

    #[cfg(test)]
    mod tests {
        use std::ptr::null;

        use iced::futures::{FutureExt, StreamExt};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SendMessageW, WS_POPUP,
        };
        use windows_sys::w;

        use super::*;

        fn wheel(distance: i16, keys: u32) -> WPARAM {
            (usize::from(distance as u16) << 16) | keys as usize
        }

        #[test]
        fn only_a_pinch_is_taken_from_the_wheel() {
            assert_eq!(factor_of(wheel(30, 0), false), None);
            assert_eq!(factor_of(wheel(120, MK_CONTROL), true), None);
            assert_eq!(factor_of(wheel(-240, MK_CONTROL), true), None);
            assert!(factor_of(wheel(7, MK_CONTROL), true).unwrap() > 1.0);
            let (closer, apart) = (wheel(-9, MK_CONTROL), wheel(9, MK_CONTROL));
            let both = factor_of(closer, false).unwrap() * factor_of(apart, false).unwrap();
            assert!((both - 1.0).abs() < 1e-5);
        }

        #[test]
        fn a_pinch_on_a_window_arrives_with_its_place() {
            unsafe {
                let class = w!("STATIC");
                let none = std::ptr::null_mut();
                let window = CreateWindowExW(
                    0,
                    class,
                    null(),
                    WS_POPUP,
                    100,
                    50,
                    400,
                    300,
                    none,
                    none,
                    none,
                    null(),
                );
                assert!(!window.is_null());
                let mut pinches = listen(window).unwrap();
                let place = (80_isize << 16) | 130;
                SendMessageW(window, WM_MOUSEWHEEL, wheel(12, MK_CONTROL), place);
                SendMessageW(window, WM_MOUSEWHEEL, wheel(120, 0), place);
                let (factor, at) = pinches.next().now_or_never().unwrap().unwrap();
                assert!((factor - 0.1_f32.exp()).abs() < 1e-5);
                assert_eq!(at, Point::new(30.0, 30.0));
                assert!(pinches.next().now_or_never().is_none());
                DestroyWindow(window);
                assert_eq!(pinches.next().now_or_never(), Some(None));
            }
        }
    }
}
