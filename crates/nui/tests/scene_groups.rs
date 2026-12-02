//! Step 2 of `docs/spec-animation-engine.md` (§8.1): `Scene` groups.
//!
//! Structural tests pin the composition rules (opacity multiplies, offsets add,
//! clips move only when pushed inside a group, overlays suspend the stack), and
//! the pixel tests render the same reference/grouped scene on both backends and
//! prove that every primitive kind translated by `(10, 20)` and lost half its
//! alpha.

use nui::{rasterize_cpu, FontEngine, FontFace, GroupState, Renderer, Scene, TextSystem};

const W: u32 = 240;
const H: u32 = 160;
const SHIFT: (u32, u32) = (10, 20);

// ---------------------------------------------------------------------------
// Scene layout shared by both backends
// ---------------------------------------------------------------------------

/// Five well-separated primitives, one per kind. Coordinates are chosen so that
/// the `(10, 20)` group shift never overlaps a neighbour's original or shifted
/// footprint — each probe point is therefore either fully lit or fully
/// background.
fn build_scene(ts: &mut TextSystem, group: Option<GroupState>) -> Scene {
    let mut s = Scene::new();
    s.clear_all((0, 0, 0));
    if let Some(g) = group {
        s.push_group(g);
    }

    // kind 0 — rounded rect, white fill, bright red border.
    s.rounded_rect(
        10.0,
        8.0,
        44.0,
        32.0,
        6.0,
        (255, 255, 255, 255),
        (255, 0, 0, 255),
        2.0,
    );

    // kind 1 — Swash glyph.
    s.text(
        ts,
        FontFace::Regular,
        FontEngine::Swash,
        "H",
        80.0,
        40.0,
        32.0,
        (255, 255, 255, 255),
    );

    // kind 3 — SDF shadow ring (peak coverage is 0.5 by construction).
    s.shadow(140.0, 8.0, 40.0, 28.0, 8.0, 12.0, (255, 255, 255, 255));

    // kind 4 — thick capsule line.
    s.line(20.0, 100.0, 110.0, 100.0, 6.0, (255, 255, 255, 255));

    // kind 5 — solid white RGBA image quad.
    s.set_image(8, 8, vec![255u8; 8 * 8 * 4]);
    s.image_quad(150.0, 90.0, 24.0, 24.0);

    if group.is_some() {
        s.pop_group();
    }
    s
}

/// The glyph instance's pixel box, read back from the display list.
fn glyph_box(scene: &Scene) -> (u32, u32, u32, u32) {
    let inst = scene
        .instances
        .iter()
        .find(|i| (i.params[2] + 0.5) as i32 == 1)
        .expect("scene has a Swash glyph instance");
    (
        inst.rect[0] as u32,
        inst.rect[1] as u32,
        inst.rect[2] as u32,
        inst.rect[3] as u32,
    )
}

// ---------------------------------------------------------------------------
// Pixel helpers
// ---------------------------------------------------------------------------

fn lum(img: &[u8], x: u32, y: u32) -> i32 {
    let i = ((y as usize) * (W as usize) + x as usize) * 4;
    (img[i] as i32)
        .max(img[i + 1] as i32)
        .max(img[i + 2] as i32)
}

fn alpha(img: &[u8], x: u32, y: u32) -> u8 {
    img[((y as usize) * (W as usize) + x as usize) * 4 + 3]
}

/// Brightest pixel inside `(x, y, w, h)`; ties resolve to the first (topmost,
/// then leftmost) pixel, which keeps the probe on the glyph's left stem — the
/// region the `+10` shift cannot cover.
fn peak_in(img: &[u8], bx: (u32, u32, u32, u32)) -> (u32, u32, i32) {
    let mut best = (0u32, 0u32, -1i32);
    for y in bx.1..bx.1 + bx.3 {
        for x in bx.0..bx.0 + bx.2 {
            let l = lum(img, x, y);
            if l > best.2 {
                best = (x, y, l);
            }
        }
    }
    best
}

struct Case {
    name: &'static str,
    orig: (u32, u32),
    ref_lo: i32,
    ref_hi: i32,
    half_lo: i32,
    half_hi: i32,
}

/// Assert, for every primitive kind, that the reference pixel is lit at full
/// intensity, that the grouped image leaves that pixel at the background, and
/// that the pixel one group-shift away carries the half-alpha result.
fn assert_all_kinds(tag: &str, img_ref: &[u8], img_grp: &[u8], glyph: (u32, u32, i32), cpu: bool) {
    // `kind = 1` rides Swash's linear-light gamma, where half coverage of white
    // on black lands far above 128; the other kinds blend naively and halve.
    let glyph_half = if cpu { (195, 212) } else { (120, 134) };
    let cases = vec![
        Case {
            name: "kind 0 (rounded rect)",
            orig: (20, 24),
            ref_lo: 250,
            ref_hi: 255,
            half_lo: 122,
            half_hi: 133,
        },
        Case {
            name: "kind 1 (Swash glyph)",
            orig: (glyph.0, glyph.1),
            ref_lo: 250,
            ref_hi: 255,
            half_lo: glyph_half.0,
            half_hi: glyph_half.1,
        },
        Case {
            name: "kind 3 (SDF shadow)",
            // Top edge of the glow ring: the only shadow row outside the
            // shifted rect, which the GPU fills even where the CPU masks it.
            orig: (160, 7),
            ref_lo: 108,
            ref_hi: 116,
            half_lo: 52,
            half_hi: 60,
        },
        Case {
            name: "kind 4 (capsule line)",
            orig: (60, 100),
            ref_lo: 250,
            ref_hi: 255,
            half_lo: 122,
            half_hi: 133,
        },
        Case {
            name: "kind 5 (image quad)",
            orig: (160, 100),
            ref_lo: 250,
            ref_hi: 255,
            half_lo: 122,
            half_hi: 133,
        },
    ];

    for c in cases {
        // The glyph probe must sit left of the shifted glyph, or the "translated
        // away" assertion would be checking the wrong thing.
        if c.name.starts_with("kind 1") {
            assert!(
                c.orig.0 < 80 + SHIFT.0,
                "{tag}: glyph probe {:?} lands inside the shifted glyph",
                c.orig
            );
        }
        let r = lum(img_ref, c.orig.0, c.orig.1);
        assert!(
            (c.ref_lo..=c.ref_hi).contains(&r),
            "{tag} {}: reference intensity {r} at {:?} outside {}=..={}",
            c.name,
            c.orig,
            c.ref_lo,
            c.ref_hi
        );

        let gone = lum(img_grp, c.orig.0, c.orig.1);
        assert_eq!(
            gone, 0,
            "{tag} {}: original region still lit ({gone}) at {:?} — content did not translate",
            c.name, c.orig
        );

        let shifted = (c.orig.0 + SHIFT.0, c.orig.1 + SHIFT.1);
        let g = lum(img_grp, shifted.0, shifted.1);
        assert!(
            (c.half_lo..=c.half_hi).contains(&g),
            "{tag} {}: grouped intensity {g} at {shifted:?} outside {}=..={} (reference {r})",
            c.name,
            c.half_lo,
            c.half_hi
        );
        assert!(
            g < r,
            "{tag} {}: grouped pixel is not dimmer than reference ({g} vs {r})",
            c.name
        );
    }
}

// ---------------------------------------------------------------------------
// Structural tests
// ---------------------------------------------------------------------------

#[test]
fn nested_groups_compose_and_pop_restores() {
    let mut s = Scene::new();
    s.clear_all((0, 0, 0));

    s.push_group(GroupState::new(0.5, 10.0, 20.0));
    let outer = s.current_group().expect("one group active");
    assert_eq!(outer, GroupState::new(0.5, 10.0, 20.0));

    s.push_group(GroupState::new(0.4, 3.0, -4.0));
    let inner = s.current_group().expect("two groups active");
    assert!((inner.opacity - 0.2).abs() < 1e-6, "opacity multiplies");
    assert_eq!((inner.dx, inner.dy), (13.0, 16.0), "offsets add");
    assert_eq!(s.group_stack.len(), 2);

    s.pop_group();
    assert_eq!(
        s.current_group(),
        Some(outer),
        "pop restores the outer group"
    );
    s.pop_group();
    assert_eq!(s.current_group(), None);
    assert!(s.group_stack.is_empty());

    // The composed transform is what lands on the instances.
    s.push_group(GroupState::new(0.5, 10.0, 20.0));
    s.push_group(GroupState::new(0.4, 3.0, -4.0));
    s.rect(1.0, 2.0, 30.0, 40.0, (255, 255, 255, 255));
    s.pop_group();
    s.pop_group();
    let inst = s.instances.last().expect("one instance pushed");
    assert_eq!(&inst.rect, &[14.0, 18.0, 30.0, 40.0]);
    assert!((inst.fill_color[3] - 0.2).abs() < 1e-6);
}

#[test]
#[should_panic(expected = "pop_group")]
fn pop_group_on_empty_panics() {
    Scene::new().pop_group();
}

#[test]
#[should_panic(expected = "opacity")]
fn negative_opacity_panics() {
    Scene::new().push_group(GroupState::new(-0.1, 0.0, 0.0));
}

#[test]
#[should_panic(expected = "opacity")]
fn opacity_above_one_panics() {
    Scene::new().push_group(GroupState::new(1.5, 0.0, 0.0));
}

#[test]
#[should_panic(expected = "opacity")]
fn nan_opacity_panics() {
    Scene::new().push_group(GroupState::new(f32::NAN, 0.0, 0.0));
}

#[test]
#[should_panic(expected = "finite")]
fn non_finite_offset_panics() {
    Scene::new().push_group(GroupState::new(1.0, f32::INFINITY, 0.0));
}

#[test]
fn clip_inside_group_translates_clip_outside_does_not() {
    let mut s = Scene::new();
    s.clear_all((0, 0, 0));

    s.push_clip(5.0, 6.0, 100.0, 100.0);
    assert_eq!(s.current_clip(), [5.0, 6.0, 105.0, 106.0]);
    s.pop_clip();

    s.push_group(GroupState::offset(10.0, 20.0));
    s.push_clip(5.0, 6.0, 100.0, 100.0);
    assert_eq!(s.current_clip(), [15.0, 26.0, 115.0, 126.0]);
    s.pop_clip();
    s.pop_group();

    assert_eq!(s.current_clip(), [0.0, 0.0, 32768.0, 32768.0]);
}

#[test]
fn overlay_suspends_group_stack_and_clips() {
    let mut s = Scene::new();
    s.clear_all((0, 0, 0));

    s.push_group(GroupState::new(0.5, 10.0, 20.0));
    s.begin_overlay();
    s.push_clip(5.0, 6.0, 50.0, 60.0);
    assert_eq!(
        s.current_clip(),
        [5.0, 6.0, 55.0, 66.0],
        "overlay clip is not shifted by the suspended group"
    );

    s.rect(1.0, 2.0, 10.0, 10.0, (255, 255, 255, 255));
    let inst = s.overlay_instances.last().expect("instance lands in overlay");
    assert_eq!(&inst.rect, &[1.0, 2.0, 10.0, 10.0], "overlay rect not offset");
    assert_eq!(inst.fill_color[3], 1.0, "overlay not faded by the group");
    assert!(s.instances.is_empty(), "nothing leaked into the base list");
    s.pop_clip();
    s.end_overlay();
    s.pop_group();
}

#[test]
fn capsule_line_translates_both_endpoints() {
    let mut s = Scene::new();
    s.clear_all((0, 0, 0));
    s.push_group(GroupState::new(0.5, 10.0, 20.0));
    s.line(100.0, 50.0, 200.0, 50.0, 6.0, (255, 255, 255, 255));
    s.pop_group();

    let inst = s.instances.last().expect("line instance");
    assert_eq!((inst.params[2] + 0.5) as i32, 4);
    // rect is the padded bounding box: pad = thickness/2 + 1.5 = 4.5.
    assert_eq!(&inst.rect, &[105.5, 65.5, 109.0, 9.0]);
    assert_eq!(inst.border_color, [110.0, 70.0, 210.0, 70.0]);
    assert!((inst.fill_color[3] - 0.5).abs() < 1e-6);
    assert_eq!(inst.params[0], 3.0, "thickness (params[0]) is never scaled");
}

// ---------------------------------------------------------------------------
// CPU backend pixel test
// ---------------------------------------------------------------------------

#[test]
fn cpu_scene_groups_pixels() {
    let mut ts = TextSystem::new();
    ts.prepare_frame();

    let scene_ref = build_scene(&mut ts, None);
    let box_ = glyph_box(&scene_ref);
    let img_ref = rasterize_cpu(W, H, &scene_ref, &ts);

    ts.prepare_frame();
    let scene_grp = build_scene(&mut ts, Some(GroupState::new(0.5, 10.0, 20.0)));
    let img_grp = rasterize_cpu(W, H, &scene_grp, &ts);

    assert_eq!(img_ref.len(), (W * H * 4) as usize);
    assert_eq!(img_grp.len(), (W * H * 4) as usize);
    for &(x, y) in &[(20u32, 24u32), (160, 36), (60, 100)] {
        assert_eq!(alpha(&img_ref, x, y), 255, "readback alpha at ({x},{y})");
        assert_eq!(alpha(&img_grp, x, y), 255, "readback alpha at ({x},{y})");
    }

    let glyph = peak_in(&img_ref, box_);
    assert_eq!(
        glyph.2, 255,
        "full-opacity Swash glyph must render at peak intensity, got {}",
        glyph.2
    );
    assert_all_kinds("cpu", &img_ref, &img_grp, glyph, true);
}

// ---------------------------------------------------------------------------
// GPU backend pixel test
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
#[test]
fn gpu_scene_groups_pixels() {
    use winit::application::ApplicationHandler;
    use winit::dpi::PhysicalSize;
    use winit::event::WindowEvent;
    use winit::event_loop::{ActiveEventLoop, EventLoop};
    use winit::platform::windows::EventLoopBuilderExtWindows;
    use winit::window::{WindowAttributes, WindowId};

    struct Harness {
        ref_img: Vec<u8>,
        grp_img: Vec<u8>,
        glyph: (u32, u32, i32),
        err: Option<String>,
    }

    impl ApplicationHandler for Harness {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            let mut ts = TextSystem::new();
            ts.prepare_frame();

            let scene_ref = build_scene(&mut ts, None);
            let scene_grp = build_scene(&mut ts, Some(GroupState::new(0.5, 10.0, 20.0)));

            let attrs = WindowAttributes::default()
                .with_visible(false)
                .with_inner_size(PhysicalSize::new(W, H));
            match Renderer::new_gpu(event_loop, attrs, (18, 18, 20, 255)) {
                None => self.err = Some("no GL 3.3 context available".to_string()),
                Some((_win, mut renderer)) => {
                    let img_ref = renderer.render_to_rgba(W, H, &scene_ref, &mut ts);
                    let img_grp = renderer.render_to_rgba(W, H, &scene_grp, &mut ts);
                    self.glyph = peak_in(&img_ref, glyph_box(&scene_ref));
                    self.ref_img = img_ref;
                    self.grp_img = img_grp;
                }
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

    let mut builder = EventLoop::builder();
    builder.with_any_thread(true);
    let event_loop = builder.build().expect("winit event loop");
    let mut harness = Harness {
        ref_img: Vec::new(),
        grp_img: Vec::new(),
        glyph: (0, 0, 0),
        err: None,
    };
    event_loop.run_app(&mut harness).expect("event loop run");
    if let Some(e) = harness.err {
        panic!("GPU scene-group test could not run: {e}");
    }

    assert_eq!(harness.ref_img.len(), (W * H * 4) as usize);
    assert_eq!(harness.grp_img.len(), (W * H * 4) as usize);
    assert_eq!(alpha(&harness.ref_img, 20, 24), 255);
    assert_eq!(
        harness.glyph.2, 255,
        "full-opacity Swash glyph must render at peak intensity, got {}",
        harness.glyph.2
    );
    assert_all_kinds(
        "gpu",
        &harness.ref_img,
        &harness.grp_img,
        harness.glyph,
        false,
    );
}
