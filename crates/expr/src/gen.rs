use std::f32::consts::PI;

/// mulberry32 — bit-exact port of the TS rng. Division in f64 to match TS.
pub fn mulberry32(seed: u32) -> impl FnMut() -> f32 {
    let mut a = seed;
    move || {
        a = a.wrapping_add(0x6d2b79f5);
        let mut t = a;
        t = (t ^ (t >> 15)).wrapping_mul(1 | t);
        t = (t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t))) ^ t;
        ((t ^ (t >> 14)) as f64 / 4294967296.0) as f32
    }
}

pub fn bob(frame: f32, fps: f32, seed: f32, amp: f32, period: f32) -> f32 {
    (((frame / fps) / period + seed * 0.37) * PI * 2.0).sin() * amp
}

pub fn blink(frame: f32, fps: f32, seed: f32) -> f32 {
    let mut r = mulberry32((seed * 1013.0 + 77.0) as u32);
    let mut t = fps * (1.2 + r() * 2.0);
    while t < frame - fps * 0.4 { t += fps * (2.2 + r() * 1.8); }
    let d = (frame - t).abs();
    let half = fps * 0.07;
    if d > half { 1.0 } else { d / half }
}

pub struct Walk { pub leg_l: (f32, f32), pub leg_r: (f32, f32), pub arm_l: f32, pub arm_r: f32, pub bounce: f32 }

pub fn walk(phase: f32) -> Walk {
    let s = |p: f32| (p * PI * 2.0).sin();
    Walk {
        leg_l: (s(phase) * 26.0, (-s(phase + 0.25)).max(0.0) * 40.0),
        leg_r: (s(phase + 0.5) * 26.0, (-s(phase + 0.75)).max(0.0) * 40.0),
        arm_l: s(phase + 0.5) * 18.0, arm_r: s(phase) * 18.0,
        bounce: (s(phase * 2.0)).abs() * 4.0,
    }
}
