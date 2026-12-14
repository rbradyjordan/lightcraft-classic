//! Select People's split on drawn photos: no Vision, the helper's report made by hand.

use super::*;

const W: usize = 640;
const H: usize = 480;
const SIDE: usize = 128;

/// A person standing at `cx`: a head (radius 30 at y 100) over a body (an ellipse 70 × 170 at y 300).
fn body(cx: f32, x: f32, y: f32) -> bool {
    let head = (x - cx).powi(2) + (y - 100.0).powi(2) <= 30.0f32.powi(2);
    let trunk = ((x - cx) / 70.0).powi(2) + ((y - 300.0) / 170.0).powi(2) <= 1.0;
    head || trunk
}

fn head(cx: f32, x: f32, y: f32) -> bool {
    (x - cx).powi(2) + (y - 100.0).powi(2) <= 30.0f32.powi(2)
}

fn picture(f: impl Fn(f32, f32) -> [u8; 3]) -> Vec<u8> {
    (0..W * H).flat_map(|i| f((i % W) as f32 + 0.5, (i / W) as f32 + 0.5)).collect()
}

/// A plane over the whole frame at its own size.
fn frame_plane(f: impl Fn(f32, f32) -> bool) -> Plane {
    Plane { w: W, h: H, data: (0..W * H).map(|i| if f((i % W) as f32 + 0.5, (i / W) as f32 + 0.5) { 255 } else { 0 }).collect() }
}

/// A `SIDE × SIDE` grid over the frame stretched to a square.
fn square(f: impl Fn(f32, f32) -> bool) -> Vec<u8> {
    (0..SIDE * SIDE)
        .map(|i| {
            let (u, v) = (((i % SIDE) as f32 + 0.5) / SIDE as f32, ((i / SIDE) as f32 + 0.5) / SIDE as f32);
            if f(u * W as f32, v * H as f32) { 255 } else { 0 }
        })
        .collect()
}

/// A face over the head at `cx` whose crop (the whole frame) holds `mask`.
fn face(cx: f32, mask: Plane, label: u32) -> RawFace {
    RawFace {
        rect: [(cx - 30.0) / W as f32, 70.0 / H as f32, 60.0 / W as f32, 60.0 / H as f32],
        conf: 1.0,
        label,
        faces_on: 1,
        crop: [0.0, 0.0, 1.0, 1.0],
        mask,
        ..Default::default()
    }
}

fn raw(faces: Vec<RawFace>, insts: Vec<Vec<u8>>, poses: Vec<Vec<Joint>>) -> PeopleRaw {
    let seg = (0..SIDE * SIDE).map(|i| insts.iter().map(|m| m[i]).max().unwrap_or(0)).collect();
    PeopleRaw { faces, poses, side: SIDE, insts, seg }
}

/// Of the `SIDE × SIDE` coverage `c`, the cells over 0.5 that `f` holds and the IoU with `f`.
fn iou(c: &[f32], f: impl Fn(f32, f32) -> bool) -> f32 {
    let (mut both, mut either) = (0, 0);
    for (i, v) in c.iter().enumerate() {
        let (u, w) = (((i % SIDE) as f32 + 0.5) / SIDE as f32 * W as f32, ((i / SIDE) as f32 + 0.5) / SIDE as f32 * H as f32);
        let (a, b) = (*v >= 0.5, f(u, w));
        both += usize::from(a && b);
        either += usize::from(a || b);
    }
    both as f32 / either.max(1) as f32
}

/// The share of `f`'s cells that `c` covers over 0.5.
fn share(c: &[f32], f: impl Fn(f32, f32) -> bool) -> f32 {
    let (mut on, mut all) = (0, 0);
    for (i, v) in c.iter().enumerate() {
        let (u, w) = (((i % SIDE) as f32 + 0.5) / SIDE as f32 * W as f32, ((i / SIDE) as f32 + 0.5) / SIDE as f32 * H as f32);
        if f(u, w) {
            all += 1;
            on += usize::from(*v >= 0.5);
        }
    }
    on as f32 / all.max(1) as f32
}

fn core(cx: f32) -> impl Fn(f32, f32) -> bool {
    move |x, y| ((x - cx) / 18.0).powi(2) + ((y - 100.0) / 20.0).powi(2) <= 1.0
}

#[test]
fn two_people_in_one_instance_are_told_apart() {
    let (a, b) = (250.0, 370.0);
    let both = |x: f32, y: f32| body(a, x, y) || body(b, x, y);
    let rgb = picture(|x, y| if body(a, x, y) { [200, 120, 90] } else if body(b, x, y) { [190, 126, 96] } else { [10, 10, 12] });
    // Vision merged them: one crop instance under both faces, one whole-frame instance
    let mut fa = face(a, frame_plane(both), 1);
    let mut fb = face(b, frame_plane(both), 1);
    (fa.faces_on, fb.faces_on) = (2, 2);
    let s = split(&raw(vec![fb, fa], vec![square(both)], vec![]), &rgb, W, H);
    assert_eq!(s.len(), 2, "both people are listed");
    let (ca, cb) = (s.coverage(0, SIDE), s.coverage(1, SIDE));
    // each holds their own body (the lens where they overlap goes either way)
    let only_a = |x: f32, y: f32| body(a, x, y) && !body(b, x, y);
    let only_b = |x: f32, y: f32| body(b, x, y) && !body(a, x, y);
    assert!(iou(&ca, |x, y| body(a, x, y)) >= 0.85, "person 1: {}", iou(&ca, |x, y| body(a, x, y)));
    assert!(iou(&cb, |x, y| body(b, x, y)) >= 0.85, "person 2: {}", iou(&cb, |x, y| body(b, x, y)));
    assert!(share(&ca, only_b) < 0.05 && share(&cb, only_a) < 0.05, "neither spills into the other");
    // and neither holds the other's face
    assert!(share(&ca, core(b)) < 0.1 && share(&cb, core(a)) < 0.1);
    assert!(share(&ca, core(a)) > 0.9 && share(&cb, core(b)) > 0.9);
    // All People is everyone
    assert!(share(&s.union(SIDE), both) > 0.95);
}

#[test]
fn a_body_vision_gave_the_neighbour_goes_to_its_skeleton() {
    // Vision gave person 1 their head only and put their body in person 2's instance (DSCF4428)
    let (a, b) = (250.0, 400.0);
    let both = |x: f32, y: f32| body(a, x, y) || body(b, x, y);
    let rgb = picture(|x, y| if body(a, x, y) { [60, 90, 160] } else if body(b, x, y) { [170, 80, 70] } else { [8, 8, 8] });
    let fa = face(a, frame_plane(|x, y| head(a, x, y)), 1);
    let fb = face(b, frame_plane(both), 1);
    let j = |id: u8, x: f32, y: f32| Joint { id, x: x / W as f32, y: y / H as f32, conf: 0.9 };
    let pose = vec![
        j(0, a, 100.0),
        j(1, a - 10.0, 92.0),
        j(2, a + 10.0, 92.0),
        j(NECK, a, 150.0),
        j(L_SHOULDER, a + 45.0, 170.0),
        j(R_SHOULDER, a - 45.0, 170.0),
        j(ROOT, a, 330.0),
        j(L_HIP, a + 30.0, 330.0),
        j(R_HIP, a - 30.0, 330.0),
    ];
    let s = split(&raw(vec![fa, fb], vec![square(both)], vec![pose]), &rgb, W, H);
    assert_eq!(s.len(), 2);
    let (ca, cb) = (s.coverage(0, SIDE), s.coverage(1, SIDE));
    let only_a = |x: f32, y: f32| body(a, x, y) && !body(b, x, y) && !head(a, x, y);
    let only_b = |x: f32, y: f32| body(b, x, y) && !body(a, x, y);
    assert!(share(&ca, only_a) > 0.8, "the body goes with its head: {}", share(&ca, only_a));
    assert!(share(&cb, only_a) < 0.1, "not to the neighbour: {}", share(&cb, only_a));
    assert!(share(&cb, only_b) > 0.8, "the neighbour keeps their own: {}", share(&cb, only_b));
}

#[test]
fn an_outline_no_face_claims_is_someone_seen_from_behind() {
    let (a, m, b) = (110.0, 320.0, 530.0);
    let rgb = picture(|x, y| if body(a, x, y) || body(m, x, y) || body(b, x, y) { [150, 110, 90] } else { [5, 5, 5] });
    let fa = face(a, frame_plane(|x, y| body(a, x, y)), 1);
    let fb = face(b, frame_plane(|x, y| body(b, x, y)), 1);
    // whole-frame instances: the two with faces (claimed by their crops) and one with no face, in the middle
    let insts = vec![square(|x, y| body(a, x, y)), square(|x, y| body(m, x, y)), square(|x, y| body(b, x, y))];
    let s = split(&raw(vec![fa, fb], insts, vec![]), &rgb, W, H);
    assert_eq!(s.len(), 3, "the claimed outlines are not people twice; the unclaimed one is a person");
    assert!(!s.people[0].faceless && s.people[1].faceless && !s.people[2].faceless, "ordered left to right");
    assert!(share(&s.coverage(1, SIDE), |x, y| body(m, x, y)) > 0.9);
    // their picture is the top of their outline
    let f = s.people[1].face;
    assert!(f[1] < 75.0 / H as f32 && (f[0] + f[2] / 2.0 - m / W as f32).abs() < 0.03, "{f:?}");
}

#[test]
fn a_face_on_a_screen_is_not_a_person() {
    // a face high up whose crop instance (someone under the screen) starts four face heights below it
    let tv = RawFace {
        rect: [300.0 / W as f32, 20.0 / H as f32, 40.0 / W as f32, 40.0 / H as f32],
        conf: 1.0,
        label: 1,
        faces_on: 0,
        crop: [0.0, 0.0, 1.0, 1.0],
        mask: frame_plane(|x, y| (280.0..360.0).contains(&x) && y >= 220.0),
        ..Default::default()
    };
    // a face at the bottom edge with only its head in view is a person
    let low = RawFace {
        rect: [100.0 / W as f32, 400.0 / H as f32, 50.0 / W as f32, 50.0 / H as f32],
        conf: 1.0,
        label: 1,
        faces_on: 1,
        crop: [0.0, 0.0, 1.0, 1.0],
        mask: frame_plane(|x, y| (x - 125.0).powi(2) + (y - 425.0).powi(2) <= 30.0f32.powi(2)),
        ..Default::default()
    };
    let rgb = picture(|_, y| if y > 220.0 { [120, 100, 90] } else { [20, 20, 20] });
    let s = split(&raw(vec![tv, low], vec![], vec![]), &rgb, W, H);
    assert_eq!(s.len(), 1);
    assert!(s.people[0].face_rect[1] > 0.8, "the one kept is the face at the bottom");
}

#[test]
fn people_are_ordered_left_to_right_and_the_split_repeats() {
    let xs = [520.0, 110.0, 320.0];
    let rgb = picture(|x, y| if xs.iter().any(|c| body(*c, x, y)) { [140, 120, 100] } else { [0, 0, 0] });
    let faces: Vec<RawFace> = xs.iter().map(|c| face(*c, frame_plane(|x, y| body(*c, x, y)), 1)).collect();
    let r = raw(faces, vec![], vec![]);
    let (s1, s2) = (split(&r, &rgb, W, H), split(&r, &rgb, W, H));
    assert_eq!(s1.len(), 3);
    let centres: Vec<f32> = s1.people.iter().map(|p| p.face_rect[0] + p.face_rect[2] / 2.0).collect();
    assert!(centres.windows(2).all(|w| w[0] < w[1]), "{centres:?}");
    assert_eq!(s1.labels, s2.labels, "the same input gives the same people");
    assert!(share(&s1.coverage(0, SIDE), |x, y| body(110.0, x, y)) > 0.9);
}

#[test]
fn the_report_reads_back_and_bad_ones_are_refused() {
    let mut f = face(200.0, Plane { w: 3, h: 2, data: vec![0, 1, 2, 3, 4, 5] }, 2);
    f.chin = [0.3, 0.4];
    f.down = [0.0, 1.0];
    f.roll = 0.1;
    let r = PeopleRaw {
        faces: vec![f, RawFace::default()],
        poses: vec![vec![Joint { id: 5, x: 0.5, y: 0.5, conf: 0.8 }], vec![]],
        side: 4,
        insts: vec![vec![7; 16]],
        seg: vec![9; 16],
    };
    let b = r.to_bytes();
    assert_eq!(PeopleRaw::parse(&b), Ok(r.clone()));
    let mut bad = b.clone();
    bad[0] = b'X';
    assert!(PeopleRaw::parse(&bad).is_err(), "magic");
    let mut bad = b.clone();
    bad[4] = 2;
    assert!(PeopleRaw::parse(&bad).unwrap_err().contains("version"));
    assert!(PeopleRaw::parse(&b[..b.len() - 1]).is_err(), "cut short");
    let mut long = b.clone();
    long.push(0);
    assert!(PeopleRaw::parse(&long).is_err(), "runs on");
    // a joint the table doesn't have
    let mut odd = r.clone();
    odd.poses[0][0].id = 40;
    assert!(PeopleRaw::parse(&odd.to_bytes()).is_err());
    // a mask that says it is larger than what follows
    let mut big = r;
    big.faces[0].mask.w = 300;
    assert!(PeopleRaw::parse(&big.to_bytes()).is_err());
    // nothing at all
    assert!(PeopleRaw::parse(&[]).is_err());
}

#[test]
fn no_people_no_split() {
    let rgb = picture(|_, _| [30, 30, 30]);
    let s = split(&raw(vec![], vec![], vec![]), &rgb, W, H);
    assert!(s.is_empty());
    assert!(s.coverage(0, SIDE).iter().all(|v| *v == 0.0));
}

#[test]
fn a_face_no_outline_holds_still_gets_their_head() {
    // Vision's outlines see person 2's body but not their head (dark against the dark, DSCF4332's man in a cap)
    let (a, b) = (220.0, 420.0);
    let seen = |x: f32, y: f32| body(a, x, y) || (body(b, x, y) && !head(b, x, y));
    let rgb = picture(|x, y| if body(a, x, y) { [200, 150, 120] } else if body(b, x, y) { [60, 50, 45] } else { [12, 12, 12] });
    let fa = face(a, frame_plane(|x, y| body(a, x, y)), 1);
    let fb = face(b, frame_plane(|x, y| body(b, x, y) && !head(b, x, y)), 1);
    let s = split(&raw(vec![fa, fb], vec![square(|x, y| body(a, x, y)), square(|x, y| body(b, x, y) && !head(b, x, y))], vec![]), &rgb, W, H);
    assert_eq!(s.len(), 2, "both are listed");
    let cb = s.coverage(1, SIDE);
    assert!(share(&cb, core(b)) > 0.9, "their face: {}", share(&cb, core(b)));
    assert!(share(&cb, |x, y| body(a, x, y)) < 0.02, "and not the other person");
    assert!(share(&s.union(SIDE), seen) > 0.9);
}

#[test]
fn an_arm_only_the_segmentation_holds_is_still_theirs() {
    // in shadow Vision's instances stop at the shoulder while its person segmentation, a little unsure, holds the arm
    let cx = 300.0;
    let arm = |x: f32, y: f32| (360.0..560.0).contains(&x) && (230.0..270.0).contains(&y);
    let rgb = picture(|x, y| if body(cx, x, y) { [180, 130, 100] } else if arm(x, y) { [40, 30, 26] } else { [12, 12, 14] });
    let f = face(cx, frame_plane(|x, y| body(cx, x, y)), 1);
    let seg: Vec<u8> = square(|x, y| body(cx, x, y) || arm(x, y)).iter().zip(square(arm)).map(|(a, b)| if b > 0 { 120 } else { *a }).collect();
    let raw = PeopleRaw { faces: vec![f], poses: vec![], side: SIDE, insts: vec![square(|x, y| body(cx, x, y))], seg };
    let s = split(&raw, &rgb, W, H);
    assert_eq!(s.len(), 1);
    let c = s.coverage(0, SIDE);
    // the arm is theirs (at the segmentation's own, unsure 0.47), not left out
    let on_arm: Vec<f32> = c.iter().enumerate().filter(|(i, _)| {
        let (u, v) = (((i % SIDE) as f32 + 0.5) / SIDE as f32 * W as f32, ((i / SIDE) as f32 + 0.5) / SIDE as f32 * H as f32);
        arm(u, v) && u > 400.0
    }).map(|(_, v)| *v).collect();
    let mean = on_arm.iter().sum::<f32>() / on_arm.len().max(1) as f32;
    assert!(mean > 0.4, "the arm: {mean}");
    assert!(share(&c, |x, y| body(cx, x, y)) > 0.9);
}
