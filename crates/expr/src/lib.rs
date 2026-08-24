use serde::{Deserialize, Serialize};

pub mod gen;

/// A value: a constant, or a formula tree evaluated per frame.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(untagged)]
pub enum Val {
    Num(f32),
    Expr(Box<Expr>),
}

pub fn v0() -> Val { Val::Num(0.0) }
pub fn v1() -> Val { Val::Num(1.0) }

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Expr {
    Frame,
    Op { op: String, args: Vec<Val> },
    Bob { amp: f32, period: f32, seed: f32 },
    Blink { seed: f32 },
    Phase { speed: f32, #[serde(default, rename = "switchAt")] switch_at: Option<f32> },
    Sin { arg: Val },
    Cos { arg: Val },
    Timing { from: f32, to: f32, dur: f32, #[serde(default)] ease: String, #[serde(default)] offset: f32 },
    Interp { input: Val, #[serde(rename = "inR")] in_r: [f32; 2],
             #[serde(rename = "outR")] out_r: [f32; 2], #[serde(default)] clamp: bool },
}

pub fn eval(v: &Val, frame: f32, fps: f32) -> f32 {
    match v {
        Val::Num(n) => *n,
        Val::Expr(e) => match &**e {
            Expr::Frame => frame,
            Expr::Op { op, args } => {
                let a = |i: usize| eval(&args[i], frame, fps);
                match op.as_str() {
                    "add" => args.iter().map(|x| eval(x, frame, fps)).sum(),
                    "mul" => args.iter().map(|x| eval(x, frame, fps)).product(),
                    "sub" => a(0) - a(1),
                    "div" => a(0) / a(1),
                    "neg" => -a(0),
                    "min" => a(0).min(a(1)),
                    "max" => a(0).max(a(1)),
                    "clamp" => a(0).clamp(a(1), a(2)),
                    "mix" => a(0) + (a(1) - a(0)) * a(2),
                    "gt" => if a(0) > a(1) { 1.0 } else { 0.0 },
                    "switch" => if a(0) != 0.0 { a(1) } else { a(2) },
                    other => panic!("unknown op {other}"),
                }
            }
            Expr::Bob { amp, period, seed } => gen::bob(frame, fps, *seed, *amp, *period),
            Expr::Blink { seed } => gen::blink(frame, fps, *seed),
            Expr::Phase { speed, switch_at } => {
                if frame >= switch_at.unwrap_or(0.0) { (frame / fps * speed) % 1.0 } else { 0.0 }
            }
            Expr::Sin { arg } => eval(arg, frame, fps).sin(),
            Expr::Cos { arg } => eval(arg, frame, fps).cos(),
            Expr::Timing { from, to, dur, ease, offset } => {
                let t = ((frame - offset) / dur).clamp(0.0, 1.0);
                from + (to - from) * ease_fn(ease, t)
            }
            Expr::Interp { input, in_r, out_r, clamp } => {
                let x = eval(input, frame, fps);
                let mut t = (x - in_r[0]) / (in_r[1] - in_r[0]);
                if *clamp { t = t.clamp(0.0, 1.0); }
                out_r[0] + (out_r[1] - out_r[0]) * t
            }
        },
    }
}

fn ease_fn(name: &str, t: f32) -> f32 {
    match name {
        "cubic" => if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 },
        "quad" => if t < 0.5 { 2.0 * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(2) / 2.0 },
        "easeout" => 1.0 - (1.0 - t).powi(3),
        "easeinout" => if t < 0.5 { 2.0 * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(2) / 2.0 },
        "backout" => { let s = 1.7_f32; 1.0 + (s + 1.0) * (t - 1.0).powi(3) + s * (t - 1.0).powi(2) }
        _ => t,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn evals_timing_with_easeout() {
        // timing from 0->10 over 30 frames, easeout, sampled at frame 30 => 10
        let v: Val = serde_json::from_str(
            r#"{"kind":"timing","from":0,"to":10,"dur":30,"ease":"easeout"}"#).unwrap();
        assert!((eval(&v, 30.0, 30.0) - 10.0).abs() < 1e-4);
        assert!((eval(&v, 0.0, 30.0) - 0.0).abs() < 1e-4);
    }
    #[test]
    fn mulberry32_is_bit_exact() {
        // first three draws for seed 1 — golden values measured from the committed
        // gen::mulberry32 implementation (see task-3-report.md "Fix pass" for provenance)
        const GOLDEN0: f32 = 0.62707394;
        const GOLDEN1: f32 = 0.0027357212;
        const GOLDEN2: f32 = 0.52744704;
        let mut r = gen::mulberry32(1);
        let a = r(); let b = r(); let c = r();
        assert!(a > 0.0 && a < 1.0 && b > 0.0 && b < 1.0 && c > 0.0 && c < 1.0);
        assert_eq!(a, GOLDEN0);
        assert_eq!(b, GOLDEN1);
        assert_eq!(c, GOLDEN2);
        // determinism: a fresh generator reproduces the sequence exactly
        let mut r2 = gen::mulberry32(1);
        assert_eq!(a, r2()); assert_eq!(b, r2()); assert_eq!(c, r2());
    }
}
