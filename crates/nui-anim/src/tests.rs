//! The §9 test suite: every behaviour the spec calls out, one test each.

use crate::*;

fn ch_f32(eng: &mut AnimEngine, obj: u32, prop: u32) -> Channel<f32> {
    eng.channel(ObjectId(obj), Prop::<f32>::new(prop))
}

/// Timeline clocks accumulate float error, so boundary values are compared
/// with a tolerance rather than bit-exactly.
fn assert_close(actual: Option<f32>, expected: f32, what: &str) {
    match actual {
        Some(v) => assert!(
            (v - expected).abs() < 1e-5,
            "{}: expected {}, got {}",
            what,
            expected,
            v
        ),
        None => panic!("{}: expected {}, got None", what, expected),
    }
}

// ---------------------------------------------------------------- §9.1 push timing

#[test]
fn push_timing_reads_never_advance() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.timeline()
        .to(ch, 1.0)
        .duration(0.2)
        .ease(Ease::linear());
    eng.tick(0.1);
    let first = eng.value(ch);
    for _ in 0..10 {
        let _ = eng.value(ch);
    }
    assert_eq!(first, Some(0.5));
    assert_eq!(eng.value(ch), Some(0.5));
    // exactly one step per tick
    eng.tick(0.1);
    assert_eq!(eng.value(ch), Some(1.0));
}

// ------------------------------------------------------- §9.2 hidden-widget independence

#[test]
fn unread_channel_completes_on_schedule() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 7, 7);
    eng.timeline()
        .to(ch, 1.0)
        .duration(0.2)
        .ease(Ease::linear());
    // nobody reads the value — the tween still runs to completion
    eng.tick(0.2);
    assert!(!eng.is_active());
    assert_eq!(eng.value(ch), Some(1.0));
}

// ------------------------------------------------- §9.3 declarative first sighting

#[test]
fn declarative_first_sighting_snaps_without_a_tween() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.toward(ch, 0.75, 0.2, Ease::linear());
    assert_eq!(eng.value(ch), Some(0.75));
    assert!(!eng.is_active());
    eng.tick(0.016);
    assert_eq!(eng.value(ch), Some(0.75));
    assert!(!eng.is_active());
}

// ------------------------------------------- §9.4 declarative settled channel stays idle

#[test]
fn declarative_settled_channel_spawns_no_tween() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.toward(ch, 1.0, 0.2, Ease::linear());
    for _ in 0..10 {
        eng.toward(ch, 1.0, 0.2, Ease::linear());
        eng.tick(0.016);
        assert!(!eng.is_active());
    }
    assert_eq!(eng.value(ch), Some(1.0));
    assert!(eng.timeline().tween_ids().is_empty());
}

// ----------------------------------------------- §9.5 declarative mid-flight retarget

#[test]
fn declarative_retarget_starts_from_the_current_value() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.set(ch, 0.0);
    eng.toward(ch, 1.0, 1.0, Ease::linear());
    eng.tick(0.5);
    assert_eq!(eng.value(ch), Some(0.5));

    // retarget mid-flight: the new tween continues from 0.5, no discontinuity
    eng.toward(ch, 0.0, 0.2, Ease::linear());
    eng.tick(0.1);
    let v = eng.value(ch).unwrap();
    assert!(
        (v - 0.25).abs() < 1e-5,
        "retarget jumped: expected 0.25, got {}",
        v
    );
    // and completes in the new duration
    eng.tick(0.1);
    assert_eq!(eng.value(ch), Some(0.0));
}

// ------------------------------------------------------------------- §9.6 entrance

#[test]
fn entrance_animates_from_the_seeded_value() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.set(ch, 0.0);
    eng.toward(ch, 1.0, 0.2, Ease::linear());
    eng.tick(0.1);
    assert_eq!(eng.value(ch), Some(0.5));
    eng.tick(0.1);
    assert_eq!(eng.value(ch), Some(1.0));
}

// -------------------------------------------------------------- §9.7 ease catalog

#[test]
fn ease_catalog_values_at_zero_half_one() {
    let cases: &[(Ease, f32, f32, f32)] = &[
        (Ease::linear(), 0.0, 0.5, 1.0),
        (Ease::power1().ease_in(), 0.0, 0.25, 1.0),
        (Ease::power1().out(), 0.0, 0.75, 1.0),
        (Ease::power1().in_out(), 0.0, 0.5, 1.0),
        (Ease::power2().ease_in(), 0.0, 0.125, 1.0),
        (Ease::power2().out(), 0.0, 0.875, 1.0),
        (Ease::power2().in_out(), 0.0, 0.5, 1.0),
        (Ease::power3().ease_in(), 0.0, 0.0625, 1.0),
        (Ease::power3().out(), 0.0, 0.9375, 1.0),
        (Ease::power3().in_out(), 0.0, 0.5, 1.0),
        (Ease::power4().ease_in(), 0.0, 0.03125, 1.0),
        (Ease::power4().out(), 0.0, 0.96875, 1.0),
        (Ease::power4().in_out(), 0.0, 0.5, 1.0),
        (Ease::expo().ease_in(), 0.0, 0.03125, 1.0),
        (Ease::expo().out(), 0.0, 0.96875, 1.0),
        (Ease::expo().in_out(), 0.0, 0.5, 1.0),
        (Ease::circ().ease_in(), 0.0, 0.133_974_6, 1.0),
        (Ease::circ().out(), 0.0, 0.866_025_4, 1.0),
        (Ease::circ().in_out(), 0.0, 0.5, 1.0),
        (Ease::back(1.70158).ease_in(), 0.0, -0.087_697_5, 1.0),
        (Ease::back(1.70158).out(), 0.0, 1.087_697_5, 1.0),
        (Ease::back(1.70158).in_out(), 0.0, 0.5, 1.0),
        (Ease::elastic(1.0, 0.3).ease_in(), 0.0, -0.015_625, 1.0),
        (Ease::elastic(1.0, 0.3).out(), 0.0, 1.015_625, 1.0),
        (Ease::elastic(1.0, 0.3).in_out(), 0.0, 0.5, 1.0),
        (Ease::bounce().ease_in(), 0.0, 0.234_375, 1.0),
        (Ease::bounce().out(), 0.0, 0.765_625, 1.0),
        (Ease::bounce().in_out(), 0.0, 0.5, 1.0),
    ];
    for (ease, at0, at_half, at1) in cases {
        let got0 = ease.apply(0.0);
        let got_half = ease.apply(0.5);
        let got1 = ease.apply(1.0);
        assert!(
            (got0 - at0).abs() < 1e-5,
            "{:?} at 0: expected {}, got {}",
            ease,
            at0,
            got0
        );
        assert!(
            (got_half - at_half).abs() < 1e-5,
            "{:?} at 0.5: expected {}, got {}",
            ease,
            at_half,
            got_half
        );
        assert!(
            (got1 - at1).abs() < 1e-5,
            "{:?} at 1: expected {}, got {}",
            ease,
            at1,
            got1
        );
    }
}

#[test]
fn ease_custom_runs_the_given_function() {
    let ease = Ease::custom(|t| t * t);
    assert_eq!(ease.apply(0.5), 0.25);
}

#[test]
fn none_is_linear() {
    assert_eq!(Ease::none().apply(0.0), 0.0);
    assert_eq!(Ease::none().apply(0.5), 0.5);
    assert_eq!(Ease::none().apply(1.0), 1.0);
}

#[test]
fn sine_ease_values() {
    let cases: &[(Ease, f32)] = &[
        (Ease::sine().ease_in(), 0.292_893_2),
        (Ease::sine().out(), 0.707_106_8),
        (Ease::sine().in_out(), 0.5),
    ];
    for (ease, at_half) in cases {
        assert!((ease.apply(0.0) - 0.0).abs() < 1e-6);
        assert!(
            (ease.apply(0.5) - at_half).abs() < 1e-6,
            "{:?} at 0.5: expected {}, got {}",
            ease,
            at_half,
            ease.apply(0.5)
        );
        assert!((ease.apply(1.0) - 1.0).abs() < 1e-6);
    }
}

#[test]
fn steps_quantizes_into_n_levels() {
    let ease = Ease::steps(4);
    assert_eq!(ease.apply(0.0), 0.0);
    assert_eq!(ease.apply(0.24), 0.0);
    assert_eq!(ease.apply(0.25), 0.25);
    assert_eq!(ease.apply(0.5), 0.5);
    assert_eq!(ease.apply(0.99), 0.75);
    assert_eq!(ease.apply(1.0), 1.0);
}

#[test]
#[should_panic(expected = "steps ease needs n > 0")]
fn steps_zero_panics() {
    let _ = Ease::steps(0);
}

#[test]
fn cubic_bezier_matches_the_analytical_css_curve() {
    // cubic-bezier(0.1, 0.9, 0.2, 1.0) — the curve `ease_out_snappy` intends.
    let ease = Ease::cubic_bezier(0.1, 0.9, 0.2, 1.0);
    assert!((ease.apply(0.0) - 0.0).abs() < 1e-6);
    assert!(
        (ease.apply(0.5) - 0.966_236_4).abs() < 1e-5,
        "bezier at 0.5: got {}",
        ease.apply(0.5)
    );
    assert!((ease.apply(1.0) - 1.0).abs() < 1e-6);
}

// -------------------------------------------------------------- §9.8 lag smoothing

#[test]
fn lag_smoothing_clamps_long_frames_only() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.timeline()
        .to(ch, 1.0)
        .duration(1.0)
        .ease(Ease::linear());

    // a 2 s frame advances by 1/60 s, not by 2 s
    let effective = eng.tick(2.0);
    assert_eq!(effective, 1.0 / 60.0);
    let v = eng.value(ch).unwrap();
    assert!((v - 1.0 / 60.0).abs() < 1e-6, "got {}", v);

    // a 20 ms frame advances by the full 20 ms
    let effective = eng.tick(0.02);
    assert_eq!(effective, 0.02);
    let v = eng.value(ch).unwrap();
    assert!((v - (1.0 / 60.0 + 0.02)).abs() < 1e-5, "got {}", v);
}

#[test]
fn lag_smoothing_can_be_disabled() {
    let mut eng = AnimEngine::new();
    eng.set_lag_smoothing(0.0, 0.0);
    assert_eq!(eng.tick(2.0), 2.0);
}

// ---------------------------------------------------------- §9.9 single-owner invariant

#[test]
fn second_tween_interrupts_the_first() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.timeline()
        .to(ch, 1.0)
        .duration(0.2)
        .ease(Ease::linear());
    eng.tick(0.05);
    eng.timeline()
        .to(ch, 0.0)
        .duration(0.2)
        .ease(Ease::linear());
    eng.tick(0.05);

    let events: Vec<AnimEvent> = eng.drain_events().collect();
    let interrupted = events
        .iter()
        .filter(|e| matches!(e, AnimEvent::Interrupted { .. }))
        .count();
    assert_eq!(interrupted, 1, "events: {:?}", events);
    assert!(
        !events.iter().any(|e| matches!(e, AnimEvent::Completed { .. })),
        "the interrupted tween must not complete: {:?}",
        events
    );
}

#[test]
fn declarative_target_does_not_restart_a_matching_tween() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.set(ch, 0.0);
    eng.toward(ch, 1.0, 0.2, Ease::linear());
    eng.tick(0.1);
    assert_eq!(eng.value(ch), Some(0.5));
    // declaring the same target again must not restart the tween
    eng.toward(ch, 1.0, 0.2, Ease::linear());
    eng.tick(0.1);
    assert_eq!(eng.value(ch), Some(1.0));
}

// ------------------------------------------------------------ §9.10 generation safety

#[test]
fn stale_channel_cannot_touch_a_reused_slot() {
    let mut eng = AnimEngine::new();
    let ch1 = eng.channel(ObjectId(1), Prop::<f32>::new(1));
    eng.timeline()
        .to(ch1, 1.0)
        .duration(0.2)
        .ease(Ease::linear());
    eng.tick(0.05);

    eng.release(ch1);
    let ch2 = eng.channel(ObjectId(1), Prop::<f32>::new(1));
    assert_ne!(ch1.raw().gen, ch2.raw().gen, "the slot must be re-generated");
    assert_eq!(ch1.raw().index, ch2.raw().index, "the slot must be reused");

    eng.tick(0.05);
    // the stale tween must not write into the new occupant's slot
    assert_eq!(eng.value(ch2), None);
    assert_eq!(eng.value(ch1), None);
}

#[test]
fn release_object_releases_every_channel_of_the_object() {
    let mut eng = AnimEngine::new();
    let a = ch_f32(&mut eng, 3, 1);
    let b = ch_f32(&mut eng, 3, 2);
    let other = ch_f32(&mut eng, 4, 1);
    eng.set(a, 1.0);
    eng.set(b, 2.0);
    eng.set(other, 3.0);

    eng.release_object(ObjectId(3));
    assert_eq!(eng.value(a), None);
    assert_eq!(eng.value(b), None);
    assert_eq!(eng.value(other), Some(3.0));
}

// ------------------------------------------------------------ §9.11 position parameters

#[test]
fn position_parameters_resolve_to_the_expected_offsets() {
    let mut eng = AnimEngine::new();
    let a = ch_f32(&mut eng, 1, 1);
    let b = ch_f32(&mut eng, 2, 1);
    let c = ch_f32(&mut eng, 3, 1);
    let d = ch_f32(&mut eng, 4, 1);
    let e = ch_f32(&mut eng, 5, 1);
    let f = ch_f32(&mut eng, 6, 1);
    let g = ch_f32(&mut eng, 7, 1);
    let h = ch_f32(&mut eng, 8, 1);
    let i = ch_f32(&mut eng, 9, 1);

    let mut tl = Timeline::new();
    tl.label("open", 0.4);
    tl.to(a, 1.0).duration(0.2); // default: end of content (0.0)
    tl.to(b, 1.0).duration(0.2).at(Position::PreviousStart); // 0.0
    tl.to(c, 1.0).duration(0.2).at(Position::PreviousEnd); // 0.2
    tl.to(d, 1.0).duration(0.2).at(Position::PreviousStartOffset(0.05)); // 0.25
    tl.to(e, 1.0).duration(0.2).at(Position::PreviousEndOffset(0.1)); // 0.55
    tl.to(f, 1.0).duration(0.2).at(Position::Absolute(0.5)); // 0.5
    tl.to(g, 1.0).duration(0.2).at(Position::Label("open")); // 0.4
    tl.to(h, 1.0).duration(0.2).at(Position::LabelAfter("open", 0.1)); // 0.5
    tl.to(i, 1.0).duration(0.2).at(Position::After(0.1)); // content end 0.75 + 0.1

    let mut starts = tl.tween_starts();
    starts.sort_by(|x, y| x.partial_cmp(y).unwrap());
    assert_eq!(
        starts,
        vec![0.0, 0.0, 0.2, 0.25, 0.4, 0.5, 0.5, 0.55, 0.85],
        "resolved positions"
    );
}

#[test]
fn position_parameters_place_children_in_time() {
    let mut eng = AnimEngine::new();
    let a = ch_f32(&mut eng, 1, 1);
    let b = ch_f32(&mut eng, 2, 1);
    let mut tl = Timeline::new();
    tl.to(a, 1.0).duration(0.2).ease(Ease::linear());
    tl.to(b, 1.0).duration(0.2).ease(Ease::linear()).at(Position::After(0.1));
    eng.add_timeline(tl);

    eng.tick(0.1);
    assert_close(eng.value(a), 0.5, "a at 0.1 s");
    assert_eq!(eng.value(b), None, "b must not have started yet");
    eng.tick(0.2);
    assert_close(eng.value(a), 1.0, "a at 0.3 s");
    assert_close(eng.value(b), 0.0, "b starts at 0.3 s");
    eng.tick(0.1);
    assert_close(eng.value(b), 0.5, "b at 0.4 s");
}

// -------------------------------------------------------- §9.12 auto-removal / restart

#[test]
fn completed_root_tween_is_removed_and_the_engine_goes_idle() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.timeline()
        .to(ch, 1.0)
        .duration(0.2)
        .ease(Ease::linear());
    eng.tick(0.2);
    assert!(!eng.is_active());
    assert!(eng.timeline().tween_ids().is_empty());
}

#[test]
fn tween_added_after_ten_seconds_starts_at_now() {
    let mut eng = AnimEngine::new();
    eng.set_lag_smoothing(0.0, 0.0);
    let ch = ch_f32(&mut eng, 1, 1);
    eng.tick(10.0);

    eng.timeline()
        .to(ch, 1.0)
        .duration(0.2)
        .ease(Ease::linear());
    eng.tick(0.1);
    let v = eng.value(ch).unwrap();
    assert!(
        (v - 0.5).abs() < 1e-4,
        "the tween must start now, not in the past: got {}",
        v
    );
}

// ---------------------------------------------------------- §9.13 seek and reverse

#[test]
fn user_timeline_seeks_and_reverses() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    let mut tl = Timeline::new();
    tl.to(ch, 1.0).duration(0.2).ease(Ease::linear());
    let id = eng.add_timeline(tl);

    eng.tick(0.2);
    assert_eq!(eng.value(ch), Some(1.0));

    // seek back to the start and replay forward
    eng.timeline_mut(id).unwrap().seek(0.0);
    eng.tick(0.1);
    assert_close(eng.value(ch), 0.5, "replayed forward");
    eng.tick(0.1);
    assert_close(eng.value(ch), 1.0, "replayed to the end");

    // reverse: the playhead runs backwards, the value unwinds
    eng.timeline_mut(id).unwrap().reverse();
    eng.tick(0.05);
    assert_close(eng.value(ch), 0.75, "reversing");
    eng.tick(0.05);
    assert_close(eng.value(ch), 0.5, "reversing");
    eng.tick(0.1);
    assert_close(eng.value(ch), 0.0, "reversed to the start");
}

// ------------------------------------------------------------- §9.14 nested timelines

#[test]
fn nested_timeline_respects_its_time_scale() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    let mut child = Timeline::new();
    child.to(ch, 1.0).duration(0.2).ease(Ease::linear());
    let mut parent = Timeline::new();
    parent
        .add_timeline(child)
        .at(Position::Start)
        .time_scale(0.5);
    eng.add_timeline(parent);

    // the child runs at half speed: 0.1 s of parent time is 0.05 s of child time
    eng.tick(0.1);
    assert_eq!(eng.value(ch), Some(0.25));
    eng.tick(0.1);
    assert_eq!(eng.value(ch), Some(0.5));
}

#[test]
fn nested_timeline_completes_and_reports_it() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    let mut child = Timeline::new();
    child.to(ch, 1.0).duration(0.2).ease(Ease::linear());
    let mut parent = Timeline::new();
    parent.add_timeline(child).at(Position::Start);
    let parent_id = parent.id;
    eng.add_timeline(parent);

    eng.tick(0.2);
    assert_eq!(eng.value(ch), Some(1.0));
    let events: Vec<AnimEvent> = eng.drain_events().collect();
    assert!(
        events.iter().any(|e| matches!(
            e,
            AnimEvent::TimelineCompleted { timeline } if *timeline == parent_id
        )),
        "the nested timeline must report completion: {:?}",
        events
    );
}

// --------------------------------------------------------- §9.15 zero-duration tween

#[test]
fn zero_duration_tween_snaps_without_nan() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.timeline()
        .to(ch, 1.0)
        .duration(0.0)
        .ease(Ease::linear());
    eng.tick(0.016);

    let v = eng.value(ch).unwrap();
    assert!(v.is_finite());
    assert_eq!(v, 1.0);
    assert!(!eng.is_active());

    let events: Vec<AnimEvent> = eng.drain_events().collect();
    let started = events
        .iter()
        .position(|e| matches!(e, AnimEvent::Started { .. }));
    let completed = events
        .iter()
        .position(|e| matches!(e, AnimEvent::Completed { .. }));
    assert!(started.is_some(), "no Started event: {:?}", events);
    assert!(completed.is_some(), "no Completed event: {:?}", events);
    assert!(started < completed, "Started must precede Completed");
    assert_eq!(
        events.len(),
        2,
        "a completed tween is not an interruption: {:?}",
        events
    );
}

// ------------------------------------------------------- §9.16 exactness on completion

#[test]
fn completion_writes_the_exact_end_value() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.set(ch, 0.1);
    eng.timeline()
        .to(ch, 0.3)
        .duration(0.2)
        .ease(Ease::power3().out());
    eng.tick(0.2);
    assert_eq!(eng.value(ch), Some(0.3));
}

#[test]
fn odd_yoyo_iteration_ends_on_the_start_value() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.set(ch, 0.25);
    eng.timeline()
        .to(ch, 0.75)
        .duration(0.2)
        .ease(Ease::linear())
        .repeat_count(1)
        .yoyo(true);
    eng.tick(0.4);
    assert_eq!(eng.value(ch), Some(0.25));
}

// --------------------------------------------------------------- §9.17 rgba linear light

#[test]
fn rgba_interpolates_in_linear_light() {
    let mut eng = AnimEngine::new();
    let ch = eng.channel(ObjectId(1), Prop::<[u8; 4]>::new(1));
    eng.set(ch, [0, 0, 0, 0]);
    eng.timeline()
        .to(ch, [255, 255, 255, 255])
        .duration(1.0)
        .ease(Ease::linear());
    eng.tick(0.5);

    let v = eng.value(ch).unwrap();
    assert_eq!(v[0], 188, "black->white midpoint in linear light");
    assert_eq!(v[1], 188);
    assert_eq!(v[2], 188);
    assert_eq!(v[3], 128, "alpha interpolates linearly");
}

// ------------------------------------------------------------ §9.18 repeat and yoyo

#[test]
fn repeat_runs_the_requested_number_of_cycles() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.set(ch, 0.0);
    eng.timeline()
        .to(ch, 1.0)
        .duration(0.1)
        .ease(Ease::linear())
        .repeat_count(2);
    // three cycles of 0.1 s
    eng.tick(0.15);
    assert_close(eng.value(ch), 0.5, "second cycle");
    eng.tick(0.15);
    assert_close(eng.value(ch), 1.0, "after the third cycle");
    assert!(!eng.is_active());
}

#[test]
fn repeat_delay_pauses_between_cycles() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.set(ch, 0.0);
    eng.timeline()
        .to(ch, 1.0)
        .duration(0.1)
        .ease(Ease::linear())
        .repeat_count(1)
        .repeat_delay(0.05);
    eng.tick(0.1);
    // the first cycle ended
    assert_close(eng.value(ch), 1.0, "first cycle ended");
    eng.tick(0.04);
    assert_close(eng.value(ch), 1.0, "still in the repeat delay");
    eng.tick(0.06);
    assert_close(eng.value(ch), 0.5, "second cycle running");
}

#[test]
fn yoyo_reverses_the_direction() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.set(ch, 0.0);
    eng.timeline()
        .to(ch, 1.0)
        .duration(0.1)
        .ease(Ease::linear())
        .repeat_count(1)
        .yoyo(true);
    eng.tick(0.05);
    assert_close(eng.value(ch), 0.5, "first half");
    eng.tick(0.05);
    assert_close(eng.value(ch), 1.0, "the yoyo cycle starts at the peak");
    eng.tick(0.05);
    assert_close(eng.value(ch), 0.5, "the yoyo cycle runs backwards");
    eng.tick(0.05);
    assert_close(eng.value(ch), 0.0, "the yoyo cycle ends at the start value");
    assert!(!eng.is_active());
}

#[test]
fn infinite_repeat_stays_active_forever() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.set(ch, 0.0);
    eng.timeline()
        .to(ch, 1.0)
        .duration(0.1)
        .ease(Ease::linear())
        .repeat_count(-1);
    for _ in 0..100 {
        eng.tick(0.05);
    }
    assert!(eng.is_active());
    let v = eng.value(ch).unwrap();
    assert!((0.0..=1.0).contains(&v), "got {}", v);
}

// ------------------------------------------------------------------ §9.19 fail-fast

#[test]
#[should_panic(expected = "label")]
fn undefined_label_panics_at_add_time() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    let mut tl = Timeline::new();
    tl.to(ch, 1.0).duration(0.2).at(Position::Label("nope"));
}

#[test]
#[should_panic(expected = "cubic-bezier")]
fn bezier_x1_out_of_range_panics() {
    let _ = Ease::cubic_bezier(1.5, 0.0, 0.0, 1.0);
}

#[test]
#[should_panic(expected = "cubic-bezier")]
fn bezier_x2_out_of_range_panics() {
    let _ = Ease::cubic_bezier(0.0, 0.0, -0.1, 1.0);
}

#[test]
#[should_panic(expected = "cubic-bezier")]
fn bezier_non_finite_control_point_panics() {
    let _ = Ease::cubic_bezier(f32::NAN, 0.0, 0.0, 1.0);
}

#[test]
#[should_panic(expected = "duration")]
fn negative_duration_panics() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.timeline().to(ch, 1.0).duration(-0.5);
}

#[test]
#[should_panic(expected = "duration")]
fn negative_declarative_duration_panics() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.toward(ch, 1.0, -0.5, Ease::linear());
}

#[test]
#[should_panic(expected = "dt")]
fn nan_dt_panics() {
    let mut eng = AnimEngine::new();
    eng.tick(f32::NAN);
}

#[test]
#[should_panic(expected = "dt")]
fn infinite_dt_panics() {
    let mut eng = AnimEngine::new();
    eng.tick(f32::INFINITY);
}

#[test]
#[should_panic(expected = "dt")]
fn negative_dt_panics() {
    let mut eng = AnimEngine::new();
    eng.tick(-0.1);
}

#[test]
#[should_panic(expected = "non-finite")]
fn nan_value_panics() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.set(ch, f32::NAN);
}

#[test]
#[should_panic(expected = "non-finite")]
fn infinite_value_panics() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.toward(ch, f32::INFINITY, 0.2, Ease::linear());
}

#[test]
#[should_panic(expected = "already interned")]
fn mismatched_prop_type_panics() {
    let mut eng = AnimEngine::new();
    let _ = eng.channel(ObjectId(1), Prop::<f32>::new(1));
    let _ = eng.channel(ObjectId(1), Prop::<[f32; 4]>::new(1));
}

#[test]
#[should_panic(expected = "time scale")]
fn negative_time_scale_panics() {
    let mut eng = AnimEngine::new();
    eng.set_time_scale(-1.0);
}

#[test]
#[should_panic(expected = "lag")]
fn adjusted_lag_above_threshold_panics() {
    let mut eng = AnimEngine::new();
    eng.set_lag_smoothing(0.5, 1.0);
}

// --------------------------------------------------------------- supporting behaviour

#[test]
fn channel_handles_compare_against_raw_indices() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    assert_eq!(ch.raw(), ch.index());

    eng.timeline()
        .to(ch, 1.0)
        .duration(0.1)
        .ease(Ease::linear());
    eng.tick(0.05);
    let events: Vec<AnimEvent> = eng.drain_events().collect();
    let started = events
        .iter()
        .find(|e| matches!(e, AnimEvent::Started { .. }))
        .expect("a Started event");
    if let AnimEvent::Started { channel, .. } = started {
        assert!(
            *channel == ch,
            "a raw index must compare to a typed channel"
        );
    }
}

#[test]
fn set_kills_the_running_driver() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.timeline()
        .to(ch, 1.0)
        .duration(0.2)
        .ease(Ease::linear());
    eng.tick(0.05);
    eng.set(ch, 0.5);
    assert_eq!(eng.value(ch), Some(0.5));
    let events: Vec<AnimEvent> = eng.drain_events().collect();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AnimEvent::Interrupted { .. })),
        "the driver must be interrupted: {:?}",
        events
    );
    eng.tick(0.05);
    assert_eq!(eng.value(ch), Some(0.5), "the killed tween must not write");
}

#[test]
fn kill_object_cancels_every_tween_of_that_object() {
    let mut eng = AnimEngine::new();
    let a = ch_f32(&mut eng, 5, 1);
    let b = ch_f32(&mut eng, 5, 2);
    eng.timeline()
        .to(a, 1.0)
        .duration(0.2)
        .ease(Ease::linear());
    eng.timeline()
        .to(b, 1.0)
        .duration(0.2)
        .ease(Ease::linear());
    eng.tick(0.05);
    eng.kill_object(ObjectId(5));
    eng.tick(0.05);
    let va = eng.value(a).unwrap();
    let vb = eng.value(b).unwrap();
    assert!((va - 0.25).abs() < 1e-5, "a must stop at 0.25, got {}", va);
    assert!((vb - 0.25).abs() < 1e-5, "b must stop at 0.25, got {}", vb);
}

#[test]
fn timeline_set_writes_a_value_without_animating() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    let mut tl = Timeline::new();
    tl.set(ch, 0.42);
    eng.add_timeline(tl);
    eng.tick(0.016);
    assert_eq!(eng.value(ch), Some(0.42));
}

#[test]
fn time_scale_slows_the_whole_engine() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.timeline()
        .to(ch, 1.0)
        .duration(1.0)
        .ease(Ease::linear());
    eng.set_time_scale(0.5);
    assert_eq!(eng.time_scale(), 0.5);
    let effective = eng.tick(0.2);
    assert_eq!(effective, 0.1);
    assert_eq!(eng.value(ch), Some(0.1));
}

#[test]
fn paused_timeline_does_not_advance() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    let mut tl = Timeline::new();
    tl.to(ch, 1.0).duration(0.2).ease(Ease::linear());
    let id = eng.add_timeline(tl);
    eng.timeline_mut(id).unwrap().pause();
    eng.tick(0.1);
    assert_eq!(eng.value(ch), None);
    assert!(!eng.is_active());
}

#[test]
fn vector_values_interpolate_component_wise() {
    let mut eng = AnimEngine::new();
    let v2 = eng.channel(ObjectId(1), Prop::<[f32; 2]>::new(1));
    let v3 = eng.channel(ObjectId(2), Prop::<[f32; 3]>::new(1));
    let v4 = eng.channel(ObjectId(3), Prop::<[f32; 4]>::new(1));
    eng.set(v2, [0.0, 10.0]);
    eng.set(v3, [0.0, 10.0, 20.0]);
    eng.set(v4, [0.0, 10.0, 20.0, 30.0]);
    eng.timeline()
        .to(v2, [10.0, 20.0])
        .duration(1.0)
        .ease(Ease::linear());
    eng.timeline()
        .to(v3, [10.0, 20.0, 30.0])
        .duration(1.0)
        .ease(Ease::linear());
    eng.timeline()
        .to(v4, [10.0, 20.0, 30.0, 40.0])
        .duration(1.0)
        .ease(Ease::linear());
    eng.tick(0.5);
    assert_eq!(eng.value(v2), Some([5.0, 15.0]));
    assert_eq!(eng.value(v3), Some([5.0, 15.0, 25.0]));
    assert_eq!(eng.value(v4), Some([5.0, 15.0, 25.0, 35.0]));
}

#[test]
fn event_mask_filters_the_event_stream() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.timeline()
        .to(ch, 1.0)
        .duration(0.2)
        .ease(Ease::linear())
        .events(EventMask::NONE);
    eng.tick(0.2);
    let events: Vec<AnimEvent> = eng.drain_events().collect();
    assert!(events.is_empty(), "masked tween must stay quiet: {:?}", events);
}

#[test]
fn immediate_tween_writes_its_start_value_up_front() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.set(ch, 5.0);
    eng.timeline()
        .to(ch, 6.0)
        .duration(0.2)
        .ease(Ease::linear())
        .immediate(true)
        .at(Position::Absolute(0.5));
    // the start value is written on the first render, before the tween runs
    eng.tick(0.016);
    assert_eq!(eng.value(ch), Some(5.0));
}

#[test]
fn timeline_clear_drops_every_child() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    let mut tl = Timeline::new();
    tl.to(ch, 1.0).duration(0.2).ease(Ease::linear());
    assert_eq!(tl.duration(), 0.2);
    assert_eq!(tl.progress(), 0.0);
    tl.clear();
    assert_eq!(tl.duration(), 0.0);
    assert!(tl.tween_ids().is_empty());
}

#[test]
fn timeline_progress_follows_the_playhead() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    let mut tl = Timeline::new();
    tl.to(ch, 1.0).duration(0.2).ease(Ease::linear());
    let id = eng.add_timeline(tl);
    eng.tick(0.1);
    let tl = eng.timeline_ref(id).unwrap();
    assert_close(Some(tl.time()), 0.1, "time");
    assert_close(Some(tl.progress()), 0.5, "progress");
    assert_close(Some(tl.duration()), 0.2, "duration");
    assert_close(Some(tl.time_scale()), 1.0, "time scale");
}

#[test]
fn label_at_end_anchors_to_the_content_end() {
    let mut eng = AnimEngine::new();
    let a = ch_f32(&mut eng, 1, 1);
    let b = ch_f32(&mut eng, 2, 1);
    let mut tl = Timeline::new();
    tl.to(a, 1.0).duration(0.2);
    tl.label_at_end("close");
    tl.to(b, 1.0).duration(0.2).at(Position::Label("close"));
    let starts = tl.tween_starts();
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[1], 0.2, "the label sits at the content end");
}

// ---------------------------------------------- regression: same-timeline ownership

#[test]
fn same_root_timeline_second_tween_interrupts_the_first() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.set(ch, 0.0);
    // Both tweens live in the root timeline and overlap on one channel.
    let first = eng
        .timeline()
        .to(ch, 1.0)
        .duration(0.2)
        .ease(Ease::linear())
        .id();
    let second = eng
        .timeline()
        .to(ch, 0.25)
        .duration(0.4)
        .ease(Ease::linear())
        .id();

    for _ in 0..4 {
        eng.tick(0.1);
    }

    let events: Vec<AnimEvent> = eng.drain_events().collect();
    let interrupted = events
        .iter()
        .filter(|e| matches!(e, AnimEvent::Interrupted { tween, .. } if *tween == first))
        .count();
    assert_eq!(
        interrupted, 1,
        "the first tween is interrupted exactly once: {:?}",
        events
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AnimEvent::Completed { tween, .. } if *tween == first)),
        "the interrupted tween must never complete: {:?}",
        events
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AnimEvent::Completed { tween, .. } if *tween == second)),
        "the second tween completes: {:?}",
        events
    );
    assert_close(eng.value(ch), 0.25, "the second tween's target wins");
}

#[test]
fn same_user_timeline_second_tween_interrupts_the_first() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.set(ch, 0.0);
    let mut tl = Timeline::new();
    let first = tl
        .to(ch, 1.0)
        .duration(0.2)
        .ease(Ease::linear())
        .at(Position::Start)
        .id();
    let second = tl
        .to(ch, 0.25)
        .duration(0.4)
        .ease(Ease::linear())
        .at(Position::Start)
        .id();
    eng.add_timeline(tl);

    for _ in 0..4 {
        eng.tick(0.1);
    }

    let events: Vec<AnimEvent> = eng.drain_events().collect();
    let interrupted = events
        .iter()
        .filter(|e| matches!(e, AnimEvent::Interrupted { tween, .. } if *tween == first))
        .count();
    assert_eq!(
        interrupted, 1,
        "the first tween is interrupted exactly once: {:?}",
        events
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AnimEvent::Completed { tween, .. } if *tween == first)),
        "the interrupted tween must never complete: {:?}",
        events
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AnimEvent::Completed { tween, .. } if *tween == second)),
        "the second tween completes: {:?}",
        events
    );
    assert_close(eng.value(ch), 0.25, "the second tween's target wins");
}

// ------------------------------------------------- regression: top-level time scale

#[test]
fn top_level_timeline_time_scale_slows_the_playhead() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.set(ch, 0.0);
    let mut tl = Timeline::new();
    tl.to(ch, 1.0).duration(1.0).ease(Ease::linear());
    tl.set_time_scale(0.5);
    let id = eng.add_timeline(tl);

    eng.tick(0.2);
    assert_close(
        Some(eng.timeline_ref(id).unwrap().time()),
        0.1,
        "the playhead advances at half speed",
    );
    assert_close(eng.value(ch), 0.1, "the tween runs at half speed");

    eng.tick(0.2);
    assert_close(
        Some(eng.timeline_ref(id).unwrap().time()),
        0.2,
        "the playhead advances at half speed",
    );
    assert_close(eng.value(ch), 0.2, "the tween runs at half speed");
}

// --------------------------------------------------------- regression: reverse pass

#[test]
fn reverse_unwinds_a_user_timeline_to_its_start() {
    let mut eng = AnimEngine::new();
    let a = ch_f32(&mut eng, 1, 1);
    let b = ch_f32(&mut eng, 1, 2);
    eng.set(a, 0.0);
    eng.set(b, 10.0);
    let mut tl = Timeline::new();
    tl.to(a, 1.0).duration(0.2).ease(Ease::linear());
    tl.to(b, 20.0).duration(0.2).ease(Ease::linear());
    let id = eng.add_timeline(tl);

    // forward: both tweens run and the timeline reports its completion
    eng.tick(0.4);
    assert_eq!(eng.value(a), Some(1.0));
    assert_eq!(eng.value(b), Some(20.0));
    let events: Vec<AnimEvent> = eng.drain_events().collect();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AnimEvent::TimelineCompleted { timeline } if *timeline == id)),
        "the forward pass completes the timeline: {:?}",
        events
    );

    // reverse: the playhead walks back to the start
    eng.timeline_mut(id).unwrap().reverse();
    eng.tick(0.25);
    eng.tick(0.25);
    assert_eq!(eng.value(a), Some(0.0), "a returns to its initial value");
    assert_eq!(eng.value(b), Some(10.0), "b returns to its initial value");
    let events: Vec<AnimEvent> = eng.drain_events().collect();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AnimEvent::TimelineCompleted { timeline } if *timeline == id)),
        "the reverse pass completes the timeline: {:?}",
        events
    );
    assert!(!eng.is_active(), "a reversed timeline must not stay active");
}

#[test]
fn play_after_reverse_resumes_forward() {
    let mut eng = AnimEngine::new();
    let a = ch_f32(&mut eng, 1, 1);
    let b = ch_f32(&mut eng, 1, 2);
    eng.set(a, 0.0);
    eng.set(b, 10.0);
    let mut tl = Timeline::new();
    tl.to(a, 1.0).duration(0.2).ease(Ease::linear());
    tl.to(b, 20.0).duration(0.2).ease(Ease::linear());
    let id = eng.add_timeline(tl);

    eng.tick(0.4);
    eng.timeline_mut(id).unwrap().reverse();
    eng.tick(0.25);
    eng.tick(0.25);
    assert_eq!(eng.value(a), Some(0.0), "the timeline is back at its start");

    // play() turns the direction around again
    eng.timeline_mut(id).unwrap().play();
    eng.tick(0.4);
    assert_eq!(eng.value(a), Some(1.0), "a runs forward again");
    assert_eq!(eng.value(b), Some(20.0), "b runs forward again");
}

// ----------------------------------------------------------- regression: kill state

#[test]
fn kill_clears_the_channel_and_lets_a_fresh_tween_start() {
    let mut eng = AnimEngine::new();
    let ch = ch_f32(&mut eng, 1, 1);
    eng.set(ch, 0.0);
    eng.toward(ch, 1.0, 0.2, Ease::linear());
    assert!(eng.is_active(), "the declarative tween is work");

    eng.kill(ch.raw());
    assert!(!eng.is_active(), "a killed channel is not work");
    let events: Vec<AnimEvent> = eng.drain_events().collect();
    assert_eq!(
        events.len(),
        1,
        "the interruption is reported once: {:?}",
        events
    );
    assert!(
        matches!(events[0], AnimEvent::Interrupted { .. }),
        "the kill reports an interruption: {:?}",
        events
    );

    // the next tick must not report the interruption a second time
    eng.tick(0.05);
    let events: Vec<AnimEvent> = eng.drain_events().collect();
    assert!(
        events.is_empty(),
        "the interruption must not repeat: {:?}",
        events
    );

    // a fresh declarative tween starts right away
    eng.toward(ch, 1.0, 0.2, Ease::linear());
    assert!(eng.is_active(), "the fresh tween is work");
    eng.tick(0.1);
    assert_close(eng.value(ch), 0.5, "the fresh tween runs");
}

// ------------------------------------------------------- regression: fail-fast rules

#[test]
#[should_panic(expected = "mismatched AnimValue kinds")]
fn mismatched_value_kinds_panic_in_lerp() {
    let _ = AnimValue::Num(0.0).lerp(AnimValue::Vec2([1.0, 2.0]), 0.5);
}

#[test]
#[should_panic(expected = "ease input t must be finite")]
fn non_finite_ease_input_panics() {
    let _ = Ease::linear().apply(f32::NAN);
}

// -------------------------------------------------------- regression: elastic ease

#[test]
fn elastic_out_with_amplitude_above_one_starts_at_zero() {
    let v = Ease::elastic(2.0, 0.3).out().apply(0.0001);
    assert!(
        v.abs() < 0.01,
        "an elastic curve must start at 0, got {}",
        v
    );
}
