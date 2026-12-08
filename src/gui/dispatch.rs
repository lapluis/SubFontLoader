use std::{
    any::Any,
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use winsafe::{self as w, co, gui, msg, prelude::*};

pub(super) const WM_APP_DISPATCH: co::WM = unsafe { co::WM::from_raw(co::WM::APP.raw() + 1) };

type UiCallback = Box<dyn FnOnce() -> w::AnyResult<()> + Send + 'static>;

/// Non-blocking UI callback queue backed by `PostMessageW`.
///
/// Unlike WinSafe's `WindowMain::run_ui_thread` (which blocks on `SendMessageW` and can
/// deadlock during `WM_DESTROY` / worker `JoinHandle::join`), `UiDispatcher::post` never blocks
/// background worker threads and drops late callbacks cleanly once `close()` is called.
#[derive(Clone)]
pub(super) struct UiDispatcher {
    wnd: gui::WindowMain,
    queue: Arc<Mutex<VecDeque<UiCallback>>>,
    closed: Arc<AtomicBool>,
}

impl UiDispatcher {
    pub(super) fn new(wnd: gui::WindowMain) -> Self {
        Self {
            wnd,
            queue: Arc::new(Mutex::new(VecDeque::new())),
            closed: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn bind(&self) {
        let queue = Arc::clone(&self.queue);
        let closed = Arc::clone(&self.closed);
        self.wnd.on().wm(WM_APP_DISPATCH, move |_| {
            loop {
                if closed.load(Ordering::Acquire) {
                    queue.lock().unwrap().clear();
                    break;
                }
                let next = queue.lock().unwrap().pop_front();
                let Some(callback) = next else {
                    break;
                };
                callback()?;
            }
            Ok(0)
        });
    }

    pub(super) fn post<F>(&self, callback: F)
    where
        F: FnOnce() -> w::AnyResult<()> + Send + 'static,
    {
        if self.closed.load(Ordering::Acquire) {
            return;
        }

        let should_notify = {
            let mut guard = self.queue.lock().unwrap();
            if self.closed.load(Ordering::Acquire) {
                return;
            }
            let was_empty = guard.is_empty();
            guard.push_back(Box::new(callback));
            was_empty
        };

        if should_notify {
            let hwnd = self.wnd.hwnd();
            if *hwnd != w::HWND::NULL {
                let _ = unsafe {
                    hwnd.PostMessage(msg::WndMsg {
                        msg_id: WM_APP_DISPATCH,
                        wparam: 0,
                        lparam: 0,
                    })
                };
            }
        }
    }

    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.queue.lock().unwrap().clear();
    }

    pub(super) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}

pub(super) struct ProgressThrottle {
    last_emit: Instant,
    interval: Duration,
}

impl ProgressThrottle {
    pub(super) fn new(interval: Duration) -> Self {
        Self {
            last_emit: Instant::now() - Duration::from_secs(1),
            interval,
        }
    }

    pub(super) fn should_emit(&mut self, is_boundary: bool) -> bool {
        if !is_boundary && self.last_emit.elapsed() < self.interval {
            return false;
        }
        self.last_emit = Instant::now();
        true
    }
}

pub(super) fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown panic payload".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::panic_message;

    #[test]
    fn panic_message_reads_common_payloads() {
        let str_payload: Box<dyn std::any::Any + Send> = Box::new("boom");
        let string_payload: Box<dyn std::any::Any + Send> = Box::new("message".to_owned());

        assert_eq!(panic_message(str_payload.as_ref()), "boom");
        assert_eq!(panic_message(string_payload.as_ref()), "message");
    }
}
