//! Two windows at different scales share the SDK's one device scale, which the curve fills read.
//! One test in its own process: any other test that draws would move that global.
use openmultiband::{make_editor, OpenMultiband, INFO};
use openplugin::dri::goodlookindri::hardware::{device_scale, set_device_scale};
use openplugin::prelude::*;

const TICK: f32 = 1.0 / 30.0;

fn window(p: &OpenMultiband, in_3d: bool) -> Box<dyn Editor> {
    let mut e = make_editor(EditorHost::detached()).unwrap();
    e.bind(p.editor_state());
    for (k, i) in INFO.params.iter().enumerate() {
        e.param_changed(k, p.param(i.id).unwrap());
    }
    if in_3d {
        e.mouse_down(941.0, 26.0, 1);
        e.mouse_up(941.0, 26.0);
    }
    e
}

/// The host's turn: a tick, then a frame if the editor asks for one.
fn turn(e: &mut dyn Editor, dt: f32, scale: f32) -> bool {
    e.tick(dt);
    let draw = e.damage().is_none_or(|d| !d.is_empty());
    if draw {
        let _ = e.render(scale);
    }
    draw
}

#[test]
fn a_resting_window_follows_the_device_scale_another_window_sets() {
    let mut p = OpenMultiband::default();
    p.prepare(48_000.0, 512, 2);
    // Sound, then a host that stops calling: the spectrum stays up while the window comes to rest.
    for block in 0..100 {
        let mut l: Vec<f32> = (0..512).map(|i| 0.4 * ((block * 512 + i) as f32 * 0.05).sin()).collect();
        let mut r = l.clone();
        p.process_buses(&mut [&mut l[..], &mut r[..]], None, 512);
    }
    for in_3d in [false, true] {
        let mut a = window(&p, in_3d);
        for _ in 0..600 {
            turn(&mut *a, TICK, 1.0);
        }
        assert!((0..10).all(|_| !turn(&mut *a, TICK, 1.0)), "the window must come to rest");
        let own = a.render(1.0).pixels.to_vec();

        set_device_scale(2.0); // as another window's frame leaves it
        assert!(turn(&mut *a, 0.0, 1.0), "3D {in_3d}: a resting window must draw again on the new grid");
        assert_eq!(device_scale(), 1.0);
        let other = a.render(1.0).pixels.to_vec();
        assert!(own != other, "3D {in_3d}: this picture must show the grid, or the test is blind");

        // Bound again, the window draws at its next tick and not before.
        a.bind(p.editor_state());
        assert!(a.damage().is_some_and(|d| d.is_empty()), "3D {in_3d}: a bind alone must not ask for a frame");
        assert!(turn(&mut *a, 0.0, 1.0), "3D {in_3d}: the tick after a bind must draw");

        // A row of the terrain, also an unchanged one, puts the window back on its own grid.
        set_device_scale(2.0);
        turn(&mut *a, 0.2, 1.0);
        let row = a.render(1.0).pixels.to_vec();
        let on_a_row = if in_3d { own } else { other };
        assert!(row == on_a_row, "3D {in_3d}: after a row");

        // So does a row whose frame still waits when the next tick changes nothing.
        a.bind(p.editor_state());
        a.tick(0.2);
        a.tick(0.0);
        set_device_scale(2.0);
        assert!(a.render(1.0).pixels == on_a_row, "3D {in_3d}: a waiting row was dropped");
    }
}
