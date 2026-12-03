//! `cacheAsBitmap`: explicit cached surfaces (`kind = 6`).
//!
//! Three behaviours are pinned on both backends:
//! 1. **Atomic opacity** — a surface fades as one bitmap. Overlapping opaque
//!    primitives inside it never bleed through each other (per-primitive group
//!    fades would let the white rect under the red one show through).
//! 2. **Smooth scaling** — the baked bitmap samples bilinearly at 0.5x and
//!    1.5x with crisp ink and clean bounds, and half-opacity halves intensity.
//! 3. **Lifecycle** — surfaces survive `clear_all` / `clear_dynamic`,
//!    `update_surface` replaces pixels, `release_surface` invalidates the handle
//!    and a stale handle panics in `surface_quad`.

use nui::{
    rasterize_cpu, rasterize_surface_pm, FontEngine, FontFace, Renderer, Scene, TextSystem,
};

const W: u32 = 260;
const H: u32 = 240;

const BG_ATOMIC: (u8, u8, u8) = (0, 0, 0);
const BG_SCALE: (u8, u8, u8) = (40, 40, 40);
const BG_LIFE: (u8, u8, u8) = (5, 5, 5);

// ---------------------------------------------------------------------------
// Scene builders
// ---------------------------------------------------------------------------

/// 60x60 surface: opaque white rect with an opaque bright-red rect overlapping
/// its bottom-right quadrant. Drawn at half opacity it must read as half red in
/// the overlap — never white bleeding through.
fn scene_atomic() -> Scene {
    let ts = TextSystem::new();
    let mut bake = Scene::new();
    bake.clear_all((0, 0, 0));
    bake.rect(0.0, 0.0, 40.0, 40.0, (255, 255, 255, 255));
    bake.rect(20.0, 20.0, 40.0, 40.0, (255, 0, 0, 255));
    let pm = rasterize_surface_pm(60, 60, &bake, &ts);

    let mut s = Scene::new();
    s.clear_all(BG_ATOMIC);
    let id = s.create_surface(60, 60, pm);
    s.surface_quad(id, 10.0, 10.0, 60.0, 60.0, 0.5);
    s
}

/// 80x50 surface: soft dark drop shadow, dark rounded panel, white Swash "H".
/// Drawn four times: 1.0x, 0.5x and 1.5x at full opacity, plus 1.0x at half.
fn scene_scaled(ts: &mut TextSystem) -> Scene {
    let mut bake = Scene::new();
    bake.clear_all((0, 0, 0));
    bake.shadow(10.0, 10.0, 60.0, 30.0, 8.0, 8.0, (0, 0, 0, 255));
    bake.rounded_rect(
        12.0,
        8.0,
        56.0,
        34.0,
        8.0,
        (24, 26, 32, 255),
        (0, 0, 0, 0),
        0.0,
    );
    bake.text(
        ts,
        FontFace::Regular,
        FontEngine::Swash,
        "H",
        22.0,
        36.0,
        28.0,
        (255, 255, 255, 255),
    );
    let pm = rasterize_surface_pm(80, 50, &bake, ts);

    let mut s = Scene::new();
    s.clear_all(BG_SCALE);
    let id = s.create_surface(80, 50, pm);
    s.surface_quad(id, 10.0, 10.0, 80.0, 50.0, 1.0);
    s.surface_quad(id, 100.0, 10.0, 40.0, 25.0, 1.0);
    s.surface_quad(id, 10.0, 100.0, 120.0, 75.0, 1.0);
    s.surface_quad(id, 150.0, 100.0, 80.0, 50.0, 0.5);
    s
}

/// Drive the lifecycle scene through its four frames, rendering each one with
/// `render`. Returns `[initial, after clear_dynamic, after clear_all, updated]`.
fn lifecycle_images(mut render: impl FnMut(&Scene) -> Vec<u8>) -> Vec<Vec<u8>> {
    let white = vec![255u8; 20 * 20 * 4];
    let red = {
        let mut v = Vec::with_capacity(20 * 20 * 4);
        for _ in 0..20 * 20 {
            v.extend_from_slice(&[255, 0, 0, 255]);
        }
        v
    };

    let mut s = Scene::new();
    s.clear_all(BG_LIFE);
    let id = s.create_surface(20, 20, white);
    s.surface_quad(id, 10.0, 10.0, 20.0, 20.0, 1.0);
    let mut out = vec![render(&s)];

    // Cached bitmaps outlive clear_dynamic.
    s.clear_dynamic();
    assert!(s.is_surface_live(id), "surface must survive clear_dynamic");
    assert_eq!(s.surface_size(id), Some((20, 20)));
    s.surface_quad(id, 10.0, 10.0, 20.0, 20.0, 1.0);
    out.push(render(&s));

    // ... and clear_all.
    s.clear_all(BG_LIFE);
    assert!(s.is_surface_live(id), "surface must survive clear_all");
    s.surface_quad(id, 10.0, 10.0, 20.0, 20.0, 1.0);
    out.push(render(&s));

    // update_surface replaces the pixels in place.
    s.update_surface(id, 20, 20, red);
    assert!(s.is_surface_live(id), "update_surface keeps the handle valid");
    s.clear_all(BG_LIFE);
    s.surface_quad(id, 10.0, 10.0, 20.0, 20.0, 1.0);
    out.push(render(&s));

    s.release_surface(id);
    assert!(!s.is_surface_live(id));
    assert_eq!(s.surface_size(id), None);

    // The released slot is reused by the next allocation with a new gen.
    let id2 = s.create_surface(20, 20, vec![255u8; 20 * 20 * 4]);
    assert_eq!(id2.index, id.index, "released slot is reused");
    assert_ne!(id2.gen, id.gen, "reuse bumps the generation");

    out
}

// ---------------------------------------------------------------------------
// Pixel helpers
// ---------------------------------------------------------------------------

fn rgb(img: &[u8], x: u32, y: u32) -> (i32, i32, i32) {
    let i = ((y as usize) * (W as usize) + x as usize) * 4;
    (img[i] as i32, img[i + 1] as i32, img[i + 2] as i32)
}

fn lum(img: &[u8], x: u32, y: u32) -> i32 {
    let (r, g, b) = rgb(img, x, y);
    r.max(g).max(b)
}

fn peak_in(img: &[u8], x0: u32, y0: u32, x1: u32, y1: u32) -> i32 {
    let mut best = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            best = best.max(lum(img, x, y));
        }
    }
    best
}

fn assert_bg(tag: &str, img: &[u8], x: u32, y: u32, bg: (u8, u8, u8)) {
    let (r, g, b) = rgb(img, x, y);
    let (er, eg, eb) = (bg.0 as i32, bg.1 as i32, bg.2 as i32);
    assert!(
        (r - er).abs() <= 2 && (g - eg).abs() <= 2 && (b - eb).abs() <= 2,
        "{tag}: pixel ({x},{y}) = ({r},{g},{b}), expected background {bg:?}"
    );
}

fn assert_near(tag: &str, img: &[u8], x: u32, y: u32, want: (i32, i32, i32), tol: i32) {
    let got = rgb(img, x, y);
    assert!(
        (got.0 - want.0).abs() <= tol
            && (got.1 - want.1).abs() <= tol
            && (got.2 - want.2).abs() <= tol,
        "{tag}: pixel ({x},{y}) = {got:?}, expected {want:?} +/-{tol}"
    );
}

// ---------------------------------------------------------------------------
// Shared assertions
// ---------------------------------------------------------------------------

fn check_atomic(tag: &str, img: &[u8]) {
    // Overlap of white and red at 50% opacity: half red, no white bleed.
    let (r, g, b) = rgb(img, 35, 35);
    assert!(
        (118..=138).contains(&r),
        "{tag}: overlap red {r} not ~128 (white bleeding through?)"
    );
    assert!(g <= 4 && b <= 4, "{tag}: overlap leaked ({r},{g},{b})");
    // Red-only region and white-only region both land at half intensity.
    let (rr, rg, rb) = rgb(img, 60, 60);
    assert!(
        (118..=138).contains(&rr) && rg <= 4 && rb <= 4,
        "{tag}: red half-opacity pixel ({rr},{rg},{rb})"
    );
    let (wr, wg, wb) = rgb(img, 15, 15);
    assert!(
        (118..=138).contains(&wr) && (118..=138).contains(&wg) && (118..=138).contains(&wb),
        "{tag}: white half-opacity pixel ({wr},{wg},{wb})"
    );
}

fn check_scaled(tag: &str, img: &[u8]) {
    // Panel interior at 1.0x is the baked panel colour.
    assert_near(tag, img, 40, 40, (24, 26, 32), 6);
    // Scaled bounds: nothing outside each quad's rect.
    assert_bg(tag, img, 92, 12, BG_SCALE);
    assert_bg(tag, img, 96, 20, BG_SCALE);
    assert_bg(tag, img, 145, 20, BG_SCALE);
    assert_bg(tag, img, 5, 150, BG_SCALE);
    assert_bg(tag, img, 135, 150, BG_SCALE);
    assert_bg(tag, img, 235, 120, BG_SCALE);

    // Panel interiors survive the resample.
    assert_near(tag, img, 120, 22, (24, 26, 32), 8);
    assert_near(tag, img, 70, 160, (24, 26, 32), 8);

    // Ink stays crisp: white text peaks near 255 at 1.0x and 1.5x, and remains
    // clearly lit through a 0.5x downsample.
    let p_full = peak_in(img, 10, 10, 90, 60);
    let p_half = peak_in(img, 100, 10, 140, 35);
    let p_ups = peak_in(img, 10, 100, 130, 175);
    assert!(p_full > 230, "{tag}: 1.0x ink peak {p_full}");
    assert!(p_half > 170, "{tag}: 0.5x ink peak {p_half}");
    assert!(p_ups > 230, "{tag}: 1.5x ink peak {p_ups}");

    // Half opacity halves the textured intensity over the grey background.
    let p_faded = peak_in(img, 150, 100, 230, 150);
    assert!(
        (130..=170).contains(&p_faded),
        "{tag}: half-opacity ink peak {p_faded} not ~147"
    );
    assert!(p_faded < p_full - 60, "{tag}: opacity 0.5 did not dim the ink");
}

fn check_lifecycle(tag: &str, imgs: &[Vec<u8>]) {
    assert_eq!(imgs.len(), 4);
    for img in &imgs[..3] {
        assert_near(tag, img, 15, 15, (255, 255, 255), 2);
    }
    assert_near(tag, &imgs[3], 15, 15, (255, 0, 0), 2);
    for img in imgs {
        assert_bg(tag, img, 2, 2, BG_LIFE);
        assert_bg(tag, img, 40, 40, BG_LIFE);
    }
}

// ---------------------------------------------------------------------------
// CPU backend
// ---------------------------------------------------------------------------

#[test]
fn cpu_atomic_opacity_no_bleed() {
    let ts = TextSystem::new();
    let img = rasterize_cpu(W, H, &scene_atomic(), &ts);
    assert_eq!(img.len(), (W * H * 4) as usize);
    check_atomic("cpu", &img);
}

#[test]
fn cpu_scaled_surfaces_with_text() {
    let mut ts = TextSystem::new();
    ts.prepare_frame();
    let scene = scene_scaled(&mut ts);
    let img = rasterize_cpu(W, H, &scene, &ts);
    check_scaled("cpu", &img);
}

#[test]
fn cpu_surface_lifecycle() {
    let ts = TextSystem::new();
    let imgs = lifecycle_images(|s| rasterize_cpu(W, H, s, &ts));
    check_lifecycle("cpu", &imgs);
}

#[test]
#[should_panic(expected = "surface_quad: stale or invalid SurfaceId")]
fn released_surface_quad_panics() {
    let mut s = Scene::new();
    s.clear_all((0, 0, 0));
    let id = s.create_surface(4, 4, vec![0u8; 4 * 4 * 4]);
    s.release_surface(id);
    s.surface_quad(id, 0.0, 0.0, 4.0, 4.0, 1.0);
}

#[test]
#[should_panic(expected = "update_surface: stale SurfaceId")]
fn stale_surface_update_panics() {
    let mut s = Scene::new();
    let id = s.create_surface(4, 4, vec![0u8; 4 * 4 * 4]);
    s.release_surface(id);
    s.update_surface(id, 4, 4, vec![0u8; 4 * 4 * 4]);
}

#[test]
#[should_panic(expected = "create_surface: RGBA buffer length")]
fn wrong_surface_buffer_len_panics() {
    Scene::new().create_surface(4, 4, vec![0u8; 10]);
}

// ---------------------------------------------------------------------------
// GPU backend (one event loop for the whole file — winit allows one per process)
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
mod gpu {
    use super::*;
    use winit::application::ApplicationHandler;
    use winit::dpi::PhysicalSize;
    use winit::event::WindowEvent;
    use winit::event_loop::{ActiveEventLoop, EventLoop};
    use winit::platform::windows::EventLoopBuilderExtWindows;
    use winit::window::{WindowAttributes, WindowId};

    fn gpu_hook(r: &mut Renderer, ts: &mut TextSystem) -> Result<Vec<Vec<u8>>, String> {
        let mut out = Vec::new();
        out.push(r.render_to_rgba(W, H, &scene_atomic(), ts));
        let scaled = scene_scaled(ts);
        out.push(r.render_to_rgba(W, H, &scaled, ts));
        out.extend(lifecycle_images(|s| r.render_to_rgba(W, H, s, ts)));
        Ok(out)
    }

    struct Harness {
        hook: fn(&mut Renderer, &mut TextSystem) -> Result<Vec<Vec<u8>>, String>,
        images: Vec<Vec<u8>>,
        err: Option<String>,
    }

    impl ApplicationHandler for Harness {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            let mut ts = TextSystem::new();
            ts.prepare_frame();
            let attrs = WindowAttributes::default()
                .with_visible(false)
                .with_inner_size(PhysicalSize::new(W, H));
            match Renderer::new_gpu(event_loop, attrs, (18, 18, 20, 255)) {
                None => self.err = Some("no GL 3.3 context available".to_string()),
                Some((_win, mut renderer)) => match (self.hook)(&mut renderer, &mut ts) {
                    Ok(images) => self.images = images,
                    Err(e) => self.err = Some(e),
                },
            }
            event_loop.exit();
        }

        fn window_event(
            &mut self,
            _event_loop: &ActiveEventLoop,
            _id: WindowId,
            _event: WindowEvent,
        ) {
        }
    }

    #[test]
    fn gpu_cached_surfaces_pixels() {
        let mut builder = EventLoop::builder();
        builder.with_any_thread(true);
        let event_loop = builder.build().expect("winit event loop");
        let mut harness = Harness {
            hook: gpu_hook,
            images: Vec::new(),
            err: None,
        };
        event_loop.run_app(&mut harness).expect("event loop run");
        if let Some(e) = harness.err {
            panic!("GPU cached-surface test could not run: {e}");
        }
        assert_eq!(harness.images.len(), 6);
        for img in &harness.images {
            assert_eq!(img.len(), (W * H * 4) as usize);
        }

        check_atomic("gpu", &harness.images[0]);
        check_scaled("gpu", &harness.images[1]);
        check_lifecycle("gpu", &harness.images[2..]);
    }
}
