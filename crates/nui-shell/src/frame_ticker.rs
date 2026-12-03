//! Frame pacing: one background thread that wakes the host in lockstep with the
//! compositor (or a precise fixed-rate clock).
//!
//! `DwmFlush` blocks until the DWM composition cycle retires the last queued
//! frame, so a ticker parked on it inherits the real refresh rate of the display
//! (60/120/144/240 Hz) and stays in phase with the window present — something a
//! `WaitUntil(now + 16 ms)` timer can never do, because it drifts against the
//! compositor and quantizes to the ~15.6 ms OS timer tick.
//!
//! The thread is fully parked while inactive: no timer, no polling, no CPU. The
//! host calls [`FrameTicker::set_active`] from its event-loop idle hook, which
//! costs one relaxed atomic load when the state is unchanged.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// 60 Hz fallback cadence, used when DWM is unavailable or on non-Windows hosts.
const VSYNC_FALLBACK: Duration = Duration::from_nanos(16_667_000);

/// How often the vsync pacer re-probes `DwmFlush` after it failed (~2 s of
/// fallback frames at 60 Hz).
#[cfg(target_os = "windows")]
const DWM_REPROBE_FRAMES: u32 = 120;

/// Frame cadence requested by the host.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FramePacing {
    /// Lock to the Windows DWM composition cycle via `DwmFlush()`. Adapts to the
    /// real display refresh rate on both the GPU and the CPU backend, because
    /// both present into the same composition pipeline.
    Vsync,
    /// Fixed cadence on a high-resolution waitable timer (no 15.6 ms timer
    /// quantization).
    FixedFps(f64),
}

impl FramePacing {
    /// # Panics
    /// [`FramePacing::FixedFps`] demands a finite `fps > 0.0`.
    fn validate(self) -> FramePacing {
        if let FramePacing::FixedFps(fps) = self {
            assert!(
                fps.is_finite() && fps > 0.0,
                "FramePacing::FixedFps needs a finite fps > 0, got {fps}"
            );
        }
        self
    }
}

struct State {
    active: bool,
    stop: bool,
    /// Latest cadence. The worker reads it before every wait, so a host can
    /// switch between base and high rate without restarting the thread.
    pacing: FramePacing,
}

impl Default for State {
    fn default() -> Self {
        State {
            active: false,
            stop: false,
            pacing: FramePacing::Vsync,
        }
    }
}

struct Shared {
    state: Mutex<State>,
    cvar: Condvar,
    /// Mirrors `state.active` for lock-free reads on the hot path.
    active: AtomicBool,
    /// A tick was sent and the host has not acked it yet.
    pending: AtomicBool,
    stop: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A poisoned lock can only mean a panic inside the ticker thread, in
        // which case the state is still structurally valid; recover it so a
        // host-side drop can still join instead of double-panicking.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A synced frame clock running on a dedicated background thread.
pub struct FrameTicker {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl FrameTicker {
    /// Starts the ticker. `wake` is invoked once per frame while active; it
    /// returns `false` when the host's event loop has shut down, which stops
    /// the thread.
    ///
    /// # Panics
    /// [`FramePacing::FixedFps`] demands a finite `fps > 0.0`.
    pub fn start(pacing: FramePacing, wake: impl Fn() -> bool + Send + 'static) -> FrameTicker {
        let pacing = pacing.validate();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                pacing,
                ..State::default()
            }),
            cvar: Condvar::new(),
            active: AtomicBool::new(false),
            pending: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });
        let worker = shared.clone();
        let handle = thread::Builder::new()
            .name("nui-frame-ticker".to_string())
            .spawn(move || run(worker, &wake))
            .expect("failed to spawn nui-frame-ticker thread");
        FrameTicker {
            shared,
            thread: Some(handle),
        }
    }

    /// Enables or disables ticking. Cheap on every call: an unchanged state is
    /// a single relaxed atomic load, a transition additionally takes the lock
    /// and notifies the parked thread.
    pub fn set_active(&self, active: bool) {
        if self.shared.active.swap(active, Ordering::AcqRel) == active {
            return;
        }
        self.shared.lock().active = active;
        self.shared.cvar.notify_one();
    }

    pub fn is_active(&self) -> bool {
        self.shared.active.load(Ordering::Acquire)
    }

    /// Replaces the frame cadence in place. The worker reads the latest pacing
    /// before every wait, so a host that needs full rate only while something
    /// animates can switch between cadences without restarting the thread.
    /// A change may only take effect after an already in-flight wait.
    ///
    /// # Panics
    /// [`FramePacing::FixedFps`] demands a finite `fps > 0.0`.
    pub fn set_pacing(&self, pacing: FramePacing) {
        let pacing = pacing.validate();
        let changed = {
            let mut state = self.shared.lock();
            let changed = state.pacing != pacing;
            state.pacing = pacing;
            changed
        };
        if changed {
            self.shared.cvar.notify_one();
        }
    }

    /// The cadence the worker will use for its next wait.
    pub fn pacing(&self) -> FramePacing {
        self.shared.lock().pacing
    }

    /// Releases the next tick. The host calls this when it handles the wake
    /// event; without it a slow frame suppresses further ticks instead of
    /// piling them up in the event queue.
    pub fn ack_tick(&self) {
        self.shared.pending.store(false, Ordering::Release);
    }
}

impl Drop for FrameTicker {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.lock().stop = true;
        self.shared.cvar.notify_all();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn run(shared: Arc<Shared>, wake: &(dyn Fn() -> bool + Send)) {
    let mut pacer = Pacer::new();
    loop {
        let pacing = {
            let mut state = shared.lock();
            while !state.active && !state.stop {
                state = shared
                    .cvar
                    .wait(state)
                    .unwrap_or_else(|e| e.into_inner());
            }
            if state.stop {
                return;
            }
            state.pacing
        };

        pacer.wait(pacing);

        if shared.stop.load(Ordering::Acquire) {
            return;
        }
        // Deactivated while the frame was in flight — drop it.
        if !shared.active.load(Ordering::Acquire) {
            continue;
        }
        // One tick in flight at a time: a duplicate would make the host render
        // the same frame twice with no ack in between.
        if !shared.pending.swap(true, Ordering::AcqRel) && !wake() {
            return;
        }
    }
}

#[cfg(not(target_os = "windows"))]
struct Pacer;

#[cfg(not(target_os = "windows"))]
impl Pacer {
    fn new() -> Self {
        Pacer
    }

    fn wait(&mut self, pacing: FramePacing) {
        let interval = match pacing {
            FramePacing::Vsync => VSYNC_FALLBACK,
            FramePacing::FixedFps(fps) => Duration::from_secs_f64(1.0 / fps),
        };
        thread::sleep(interval);
    }
}

#[cfg(target_os = "windows")]
struct Pacer {
    timer: Option<win::Timer>,
    dwm_ok: bool,
    dwm_failure_logged: bool,
    reprobe_in: u32,
}

#[cfg(target_os = "windows")]
impl Pacer {
    fn new() -> Self {
        Pacer {
            timer: win::Timer::new(),
            dwm_ok: true,
            dwm_failure_logged: false,
            reprobe_in: 0,
        }
    }

    fn wait(&mut self, pacing: FramePacing) {
        let interval = match pacing {
            FramePacing::Vsync => {
                if self.dwm_ok {
                    if unsafe { win::DwmFlush() } == 0 {
                        return;
                    }
                    self.dwm_ok = false;
                    self.reprobe_in = DWM_REPROBE_FRAMES;
                    if !self.dwm_failure_logged {
                        self.dwm_failure_logged = true;
                        nui::diag::diag(
                            "frame_ticker: DwmFlush failed (DWM unavailable, RDP or locked session) \
                             — 60 Hz waitable-timer fallback",
                        );
                    }
                } else if self.reprobe_in == 0 {
                    if unsafe { win::DwmFlush() } == 0 {
                        self.dwm_ok = true;
                        nui::diag::diag("frame_ticker: DwmFlush recovered — back on vsync");
                        return;
                    }
                    self.reprobe_in = DWM_REPROBE_FRAMES;
                } else {
                    self.reprobe_in -= 1;
                }
                VSYNC_FALLBACK
            }
            FramePacing::FixedFps(fps) => Duration::from_secs_f64(1.0 / fps),
        };
        self.sleep(interval);
    }

    fn sleep(&mut self, interval: Duration) {
        if let Some(timer) = &self.timer {
            if timer.wait(interval) {
                return;
            }
            self.timer = None;
            nui::diag::diag("frame_ticker: high-resolution timer failed — thread::sleep fallback");
        }
        thread::sleep(interval);
    }
}

/// Real monitor refresh rate reported by DWM, e.g. `59.94` or `143.98`.
/// `None` when DWM cannot answer (non-Windows, RDP, composition disabled).
#[cfg(target_os = "windows")]
pub fn dwm_refresh_hz() -> Option<f32> {
    let mut info = win::DwmTimingInfo::new();
    // HRESULT: S_OK is 0, failures are negative.
    if unsafe { win::DwmGetCompositionTimingInfo(0, &mut info) } != 0 {
        return None;
    }
    if info.rate_refresh_denominator == 0 {
        return None;
    }
    Some(info.rate_refresh_numerator as f32 / info.rate_refresh_denominator as f32)
}

#[cfg(not(target_os = "windows"))]
pub fn dwm_refresh_hz() -> Option<f32> {
    None
}

#[cfg(target_os = "windows")]
mod win {
    use std::os::raw::c_void;
    use std::time::Duration;

    const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x0000_0002;
    const TIMER_ALL_ACCESS: u32 = 0x001F_0003;
    const INFINITE: u32 = 0xFFFF_FFFF;

    #[link(name = "dwmapi")]
    extern "system" {
        pub fn DwmFlush() -> i32;
        pub fn DwmGetCompositionTimingInfo(hwnd: isize, info: *mut DwmTimingInfo) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateWaitableTimerExW(
            attributes: *const c_void,
            name: *const u16,
            flags: u32,
            access: u32,
        ) -> isize;
        fn SetWaitableTimer(
            timer: isize,
            due: *const i64,
            period: i32,
            routine: *const c_void,
            arg: *const c_void,
            resume: i32,
        ) -> i32;
        fn WaitForSingleObject(handle: isize, millis: u32) -> u32;
        fn CloseHandle(handle: isize) -> i32;
    }

    /// `DWM_TIMING_INFO` is declared inside `#include <pshpack1.h>`, so it has
    /// no interior padding: `cbSize` at 0, `rateRefresh` at 4, then opaque
    /// fields. The first three words match a natural `repr(C)` prefix, and the
    /// opaque tail keeps `cbSize` (which DWM validates exactly) at 292 bytes.
    #[repr(C)]
    pub struct DwmTimingInfo {
        pub cb_size: u32,
        pub rate_refresh_numerator: u32,
        pub rate_refresh_denominator: u32,
        _tail: [u8; 280],
    }

    const _: () = assert!(std::mem::size_of::<DwmTimingInfo>() == 292);

    impl DwmTimingInfo {
        pub fn new() -> Self {
            DwmTimingInfo {
                cb_size: std::mem::size_of::<DwmTimingInfo>() as u32,
                rate_refresh_numerator: 0,
                rate_refresh_denominator: 0,
                _tail: [0; 280],
            }
        }
    }

    /// High-resolution waitable timer (Win10 1803+). `wait` reports `false`
    /// when the OS refuses the call so the caller can degrade to a plain sleep.
    pub struct Timer {
        handle: isize,
    }

    impl Timer {
        pub fn new() -> Option<Timer> {
            let handle = unsafe {
                CreateWaitableTimerExW(
                    std::ptr::null(),
                    std::ptr::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                )
            };
            (handle != 0).then_some(Timer { handle })
        }

        pub fn wait(&self, interval: Duration) -> bool {
            // Negative due time = relative, in 100 ns units.
            let due = -((interval.as_nanos().max(100) / 100) as i64);
            // Match winit's high-resolution timer path: the non-Ex setter is
            // the supported call for CREATE_WAITABLE_TIMER_HIGH_RESOLUTION.
            let set = unsafe {
                SetWaitableTimer(
                    self.handle,
                    &due,
                    0,
                    std::ptr::null(),
                    std::ptr::null(),
                    0,
                )
            };
            if set == 0 {
                return false;
            }
            unsafe {
                WaitForSingleObject(self.handle, INFINITE);
            }
            true
        }
    }

    impl Drop for Timer {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    fn wait_for(counter: &AtomicUsize, target: usize, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if counter.load(Ordering::SeqCst) >= target {
                return true;
            }
            thread::sleep(Duration::from_millis(2));
        }
        counter.load(Ordering::SeqCst) >= target
    }

    #[test]
    fn idle_ticker_produces_no_wakes() {
        let ticks = Arc::new(AtomicUsize::new(0));
        let counter = ticks.clone();
        let ticker = FrameTicker::start(FramePacing::FixedFps(1000.0), move || {
            counter.fetch_add(1, Ordering::SeqCst);
            true
        });
        thread::sleep(Duration::from_millis(50));
        assert_eq!(ticks.load(Ordering::SeqCst), 0, "idle ticker woke the host");
        assert!(!ticker.is_active());
        drop(ticker);
    }

    #[test]
    fn fixed_fps_ticks_only_while_active() {
        let ticks = Arc::new(AtomicUsize::new(0));
        let counter = ticks.clone();
        let ticker = FrameTicker::start(FramePacing::FixedFps(120.0), move || {
            counter.fetch_add(1, Ordering::SeqCst);
            true
        });
        ticker.set_active(true);
        let mut acked = 0;
        let deadline = Instant::now() + Duration::from_secs(2);
        while acked < 3 && Instant::now() < deadline {
            let now = ticks.load(Ordering::SeqCst);
            if now > acked {
                acked = now;
                ticker.ack_tick();
            }
            thread::sleep(Duration::from_millis(2));
        }
        assert!(acked >= 3, "expected 3 ticks at 120 fps, saw {acked}");

        ticker.set_active(false);
        thread::sleep(Duration::from_millis(50));
        let settled = ticks.load(Ordering::SeqCst);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(
            ticks.load(Ordering::SeqCst),
            settled,
            "ticker kept waking after deactivation"
        );
        drop(ticker);
    }

    #[test]
    fn ticks_coalesce_until_acked() {
        let ticks = Arc::new(AtomicUsize::new(0));
        let counter = ticks.clone();
        let ticker = FrameTicker::start(FramePacing::FixedFps(120.0), move || {
            counter.fetch_add(1, Ordering::SeqCst);
            true
        });
        ticker.set_active(true);
        assert!(wait_for(&ticks, 1, Duration::from_secs(2)), "no first tick");
        // ~14 frame intervals without an ack: must stay at exactly one tick.
        thread::sleep(Duration::from_millis(120));
        assert_eq!(
            ticks.load(Ordering::SeqCst),
            1,
            "unacked ticks piled up in the queue"
        );
        ticker.ack_tick();
        assert!(
            wait_for(&ticks, 2, Duration::from_secs(2)),
            "ack did not release the next tick"
        );
        ticker.set_active(false);
        drop(ticker);
    }

    #[test]
    fn wake_returning_false_stops_the_thread() {
        let ticks = Arc::new(AtomicUsize::new(0));
        let counter = ticks.clone();
        let ticker = FrameTicker::start(FramePacing::FixedFps(1000.0), move || {
            counter.fetch_add(1, Ordering::SeqCst);
            false
        });
        ticker.set_active(true);
        assert!(wait_for(&ticks, 1, Duration::from_secs(2)), "wake never ran");
        // Releasing the slot would let a live thread fire again.
        ticker.ack_tick();
        thread::sleep(Duration::from_millis(40));
        assert_eq!(
            ticks.load(Ordering::SeqCst),
            1,
            "ticker thread survived a false wake"
        );
        drop(ticker);
    }

    #[test]
    #[should_panic(expected = "FramePacing::FixedFps")]
    fn fixed_fps_zero_panics() {
        let _ = FrameTicker::start(FramePacing::FixedFps(0.0), || true);
    }

    #[test]
    #[should_panic(expected = "FramePacing::FixedFps")]
    fn fixed_fps_negative_panics() {
        let _ = FrameTicker::start(FramePacing::FixedFps(-10.0), || true);
    }

    #[test]
    #[should_panic(expected = "FramePacing::FixedFps")]
    fn fixed_fps_nan_panics() {
        let _ = FrameTicker::start(FramePacing::FixedFps(f64::NAN), || true);
    }

    /// Counts ticks observed over `window`, acking continuously so the next is
    /// released; the pace measurement the cadence switch relies on.
    fn ticks_during(ticker: &FrameTicker, counter: &AtomicUsize, window: Duration) -> usize {
        let start = counter.load(Ordering::SeqCst);
        let deadline = Instant::now() + window;
        while Instant::now() < deadline {
            // An unacked tick left over from the previous window would stall
            // this one, so release unconditionally.
            ticker.ack_tick();
            thread::sleep(Duration::from_millis(1));
        }
        counter.load(Ordering::SeqCst) - start
    }

    #[test]
    fn set_pacing_switches_cadence_without_restart() {
        let ticks = Arc::new(AtomicUsize::new(0));
        let counter = ticks.clone();
        let ticker = FrameTicker::start(FramePacing::FixedFps(1000.0), move || {
            counter.fetch_add(1, Ordering::SeqCst);
            true
        });
        ticker.set_active(true);
        let fast = ticks_during(&ticker, &ticks, Duration::from_millis(120));
        assert!(
            fast >= 20,
            "fast cadence produced only {fast} ticks in 120 ms"
        );

        ticker.set_pacing(FramePacing::FixedFps(10.0));
        assert_eq!(ticker.pacing(), FramePacing::FixedFps(10.0));
        let slow = ticks_during(&ticker, &ticks, Duration::from_millis(250));
        assert!(
            (1..=6).contains(&slow),
            "slow cadence produced {slow} ticks in 250 ms (expected ~2)"
        );

        // Switching back mid-session must work as well.
        ticker.set_pacing(FramePacing::FixedFps(1000.0));
        let fast_again = ticks_during(&ticker, &ticks, Duration::from_millis(120));
        assert!(
            fast_again >= 20,
            "cadence switch back produced only {fast_again} ticks in 120 ms"
        );
        ticker.set_active(false);
        drop(ticker);
    }

    #[test]
    fn set_pacing_to_the_same_cadence_is_a_noop() {
        let ticks = Arc::new(AtomicUsize::new(0));
        let counter = ticks.clone();
        let ticker = FrameTicker::start(FramePacing::FixedFps(100.0), move || {
            counter.fetch_add(1, Ordering::SeqCst);
            true
        });
        ticker.set_active(true);
        assert!(wait_for(&ticks, 1, Duration::from_secs(2)), "no first tick");
        ticker.ack_tick();
        assert!(wait_for(&ticks, 2, Duration::from_secs(2)), "no second tick");
        ticker.set_pacing(FramePacing::FixedFps(100.0));
        assert_eq!(ticker.pacing(), FramePacing::FixedFps(100.0));
        ticker.ack_tick();
        assert!(
            wait_for(&ticks, 3, Duration::from_secs(2)),
            "an unchanged cadence stalled the stream"
        );
        ticker.set_active(false);
        drop(ticker);
    }

    #[test]
    #[should_panic(expected = "FramePacing::FixedFps")]
    fn set_pacing_rejects_invalid_fps() {
        let ticker = FrameTicker::start(FramePacing::FixedFps(60.0), || true);
        ticker.set_pacing(FramePacing::FixedFps(0.0));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn vsync_ticks_while_active_and_stops() {
        let ticks = Arc::new(AtomicUsize::new(0));
        let counter = ticks.clone();
        let ticker = FrameTicker::start(FramePacing::Vsync, move || {
            counter.fetch_add(1, Ordering::SeqCst);
            true
        });
        ticker.set_active(true);
        let mut acked = 0;
        let deadline = Instant::now() + Duration::from_secs(3);
        while acked < 2 && Instant::now() < deadline {
            let now = ticks.load(Ordering::SeqCst);
            if now > acked {
                acked = now;
                ticker.ack_tick();
            }
            thread::sleep(Duration::from_millis(2));
        }
        assert!(acked >= 2, "expected 2 vsync ticks, saw {acked}");

        ticker.set_active(false);
        thread::sleep(Duration::from_millis(60));
        let settled = ticks.load(Ordering::SeqCst);
        thread::sleep(Duration::from_millis(80));
        assert_eq!(
            ticks.load(Ordering::SeqCst),
            settled,
            "vsync ticker kept waking after deactivation"
        );
        drop(ticker);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn dwm_refresh_rate_is_plausible_when_reported() {
        let reported = dwm_refresh_hz();
        println!("dwm_refresh_hz = {reported:?}");
        if let Some(hz) = reported {
            assert!(hz > 10.0 && hz < 1000.0, "implausible refresh rate {hz}");
        }
    }
}
