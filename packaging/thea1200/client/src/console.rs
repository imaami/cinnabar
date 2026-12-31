//! Linux virtual-console guard for `malifb` framebuffer rendering.
//!
//! When SDL2 draws directly onto `/dev/fb0` via `malifb`, the kernel's framebuffer console
//! (`fbcon`) remains in `KD_TEXT` mode with terminal echo enabled unless explicitly silenced.
//! Held movement keys (`w`, `a`, `s`, `d`) are then echoed straight onto `/dev/fb0` on top of
//! Mali's OpenGL ES frames. `ConsoleGuard` disables echo/canonical input and switches the active
//! VT to `KD_GRAPHICS` while `malifb` owns the display, restoring `KD_TEXT`, saved `termios`, and
//! cursor visibility on drop, panic, or termination signal.

/// Returns whether the active SDL2 video driver draws directly on a Linux fbdev virtual console.
pub fn should_guard_console(driver: &str) -> bool {
    driver.eq_ignore_ascii_case("malifb")
}

/// RAII guard that silences Linux `fbcon` text echo and blinking cursor while `malifb` is active.
pub struct ConsoleGuard {
    #[cfg(target_os = "linux")]
    active: bool,
}

impl ConsoleGuard {
    /// Activates the console guard when running on `malifb`; no-op on X11, Wayland, or non-Linux.
    pub fn acquire(driver: &str) -> Self {
        if !should_guard_console(driver) {
            return Self {
                #[cfg(target_os = "linux")]
                active: false,
            };
        }
        #[cfg(target_os = "linux")]
        {
            linux::acquire();
            Self { active: true }
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self {}
        }
    }
}

impl Drop for ConsoleGuard {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if self.active {
            linux::restore();
            self.active = false;
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::cell::UnsafeCell;
    use std::ffi::CStr;
    use std::mem::MaybeUninit;
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

    // Linux `include/uapi/linux/kd.h` constants (identical on x86_64 and ARM32).
    const KDSETMODE: libc::Ioctl = 0x4B3A as libc::Ioctl;
    const KDGETMODE: libc::Ioctl = 0x4B3B as libc::Ioctl;
    const KD_TEXT: libc::c_int = 0x00;
    const KD_GRAPHICS: libc::c_int = 0x01;

    struct TermiosSlot(UnsafeCell<MaybeUninit<libc::termios>>);
    // SAFETY: written once before `TERMIOS_SAVED` becomes true and read once after
    // `GUARD_ACTIVE` transitions from true to false via `SeqCst` atomic swap.
    unsafe impl Sync for TermiosSlot {}

    static GUARD_ACTIVE: AtomicBool = AtomicBool::new(false);
    static TTY_FD: AtomicI32 = AtomicI32::new(-1);
    static TTY_OWNED: AtomicBool = AtomicBool::new(false);
    static GRAPHICS_SET: AtomicBool = AtomicBool::new(false);
    static TERMIOS_SAVED: AtomicBool = AtomicBool::new(false);
    static CURSOR_HIDDEN: AtomicBool = AtomicBool::new(false);
    static SAVED_TERMIOS: TermiosSlot = TermiosSlot(UnsafeCell::new(MaybeUninit::uninit()));

    pub(super) fn acquire() {
        if GUARD_ACTIVE.swap(true, Ordering::SeqCst) {
            return;
        }
        let (fd, owned) = open_console_fd();
        if fd < 0 {
            GUARD_ACTIVE.store(false, Ordering::SeqCst);
            return;
        }
        TTY_FD.store(fd, Ordering::SeqCst);
        TTY_OWNED.store(owned, Ordering::SeqCst);

        // SAFETY: `fd` is a valid open file descriptor referring to a Linux tty/VT.
        unsafe {
            let mut orig = MaybeUninit::<libc::termios>::uninit();
            if libc::tcgetattr(fd, orig.as_mut_ptr()) == 0 {
                let saved = orig.assume_init();
                (*SAVED_TERMIOS.0.get()).write(saved);
                TERMIOS_SAVED.store(true, Ordering::SeqCst);
                let mut raw = saved;
                raw.c_lflag &= !(libc::ECHO | libc::ECHONL | libc::ICANON | libc::IEXTEN);
                let _ = libc::tcsetattr(fd, libc::TCSANOW, &raw);
                let _ = libc::tcflush(fd, libc::TCIFLUSH);
            }

            let mut current_mode: libc::c_int = KD_TEXT;
            if libc::ioctl(fd, KDGETMODE, &mut current_mode) == 0
                && current_mode == KD_TEXT
                && libc::ioctl(fd, KDSETMODE, KD_GRAPHICS) == 0
            {
                GRAPHICS_SET.store(true, Ordering::SeqCst);
            }
            if !GRAPHICS_SET.load(Ordering::SeqCst) {
                let hide = b"\x1b[?25l";
                let _ = libc::write(fd, hide.as_ptr().cast(), hide.len());
                CURSOR_HIDDEN.store(true, Ordering::SeqCst);
            }

            // Ensure crashes via Ctrl+C / SIGTERM still restore `KD_TEXT` and echo.
            let handler = handle_termination_signal as *const () as libc::sighandler_t;
            let _ = libc::signal(libc::SIGINT, handler);
            let _ = libc::signal(libc::SIGTERM, handler);
            let _ = libc::signal(libc::SIGHUP, handler);
        }

        let prev_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            prev_hook(info);
        }));
    }

    /// Restores VT text mode, saved termios, and cursor visibility. Safe to call multiple times
    /// and from async-signal handlers (uses only atomics and async-signal-safe syscalls).
    pub(super) fn restore() {
        if !GUARD_ACTIVE.swap(false, Ordering::SeqCst) {
            return;
        }
        let fd = TTY_FD.swap(-1, Ordering::SeqCst);
        if fd < 0 {
            return;
        }
        // SAFETY: `fd` is valid until closed below; all syscalls used are async-signal-safe.
        unsafe {
            if GRAPHICS_SET.swap(false, Ordering::SeqCst) {
                let _ = libc::ioctl(fd, KDSETMODE, KD_TEXT);
            }
            if CURSOR_HIDDEN.swap(false, Ordering::SeqCst) {
                let show = b"\x1b[?25h";
                let _ = libc::write(fd, show.as_ptr().cast(), show.len());
            }
            if TERMIOS_SAVED.swap(false, Ordering::SeqCst) {
                let saved = (*SAVED_TERMIOS.0.get()).assume_init_read();
                let _ = libc::tcsetattr(fd, libc::TCSANOW, &saved);
                let _ = libc::tcflush(fd, libc::TCIFLUSH);
            }
            if TTY_OWNED.swap(false, Ordering::SeqCst) {
                let _ = libc::close(fd);
            }
        }
    }

    extern "C" fn handle_termination_signal(sig: libc::c_int) {
        restore();
        // SAFETY: re-raises the original signal with default disposition so exit status matches.
        unsafe {
            let _ = libc::signal(sig, libc::SIG_DFL);
            let _ = libc::raise(sig);
        }
    }

    fn open_console_fd() -> (libc::c_int, bool) {
        // SAFETY: `isatty` and `open` use valid NUL-terminated static paths.
        unsafe {
            if libc::isatty(libc::STDIN_FILENO) == 1 {
                return (libc::STDIN_FILENO, false);
            }
            const CANDIDATES: &[&CStr] = &[c"/dev/tty", c"/dev/tty0", c"/dev/tty1"];
            for path in CANDIDATES {
                let fd = libc::open(
                    path.as_ptr(),
                    libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
                );
                if fd >= 0 {
                    return (fd, true);
                }
            }
            (-1, false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guards_only_malifb_console_driver() {
        assert!(should_guard_console("malifb"));
        assert!(should_guard_console("MaliFB"));
        assert!(!should_guard_console("x11"));
        assert!(!should_guard_console("wayland"));
        assert!(!should_guard_console(""));
    }
}
