//! Part-by-part models of the original instrument circuits, with the resistor and capacitor values
//! read from the service notes (CPU board, page 9; chorus board, page 11).
//!
//! Voltages are in volts. Each block is written the way the circuit works: OTA stages
//! that compare two voltages through a resistor divider and charge a capacitor, RC and
//! Sallen-Key filters whose corner and Q come from their parts, and the MN3009
//! bucket-brigade chip as 256 stages clocked by its own clock.

use std::f32::consts::PI;

/// Thermal voltage of a transistor junction at room temperature.
pub const VT: f32 = 0.02585;

/// Corner of an RC low-pass, in Hz.
pub fn rc_hz(r: f32, c: f32) -> f32 {
    1.0 / (2.0 * PI * r * c)
}

/// tanh(z) / z, the gain an OTA still has when its input difference is z (scaled).
#[inline]
fn tanh_ratio(z: f32) -> f32 {
    if z.abs() < 1e-3 {
        1.0 - z * z / 3.0
    } else {
        z.tanh() / z
    }
}

// ------------------------------------------------------------------ IR3109 filter

/// Each IR3109 stage sees its input through 68k into 560 ohm (R7..R17 / R6..R15).
const BETA_STAGE: f32 = 560.0 / (68_000.0 + 560.0);
/// The stage voltage at which the OTA's tanh reaches 1 (about 6.3 V). Normal sounds use the
/// part value; with resonance up the first stage rounds off earlier (see `set_first_stage`).
pub const S_STAGE: f32 = 2.0 * VT / BETA_STAGE;
/// The resonance BA662 sees the filter output through R3 100k into R1 1.5k.
const BETA_FB: f32 = 1_500.0 / (100_000.0 + 1_500.0);
/// The output voltage at which the resonance OTA starts to round off (about 3.5 V).
pub const S_FB: f32 = 2.0 * VT / BETA_FB;
/// The integrating capacitors C1..C4 of each voice.
#[cfg_attr(not(test), allow(dead_code))]
pub const C_STAGE: f32 = 240e-12;

/// Four OTA + 240 pF stages with the BA662 resonance loop (IR3109 + IC18 on page 9).
/// Solved each sample with every OTA's gain taken from how hard it was driven a moment
/// before, so the filter rounds off and sings the way the transistors do.
#[derive(Clone, Copy)]
pub struct Ir3109 {
    /// capacitor voltages (trapezoidal states)
    pub s: [f32; 4],
    /// input difference each OTA saw last sample
    d: [f32; 4],
    /// filter output last sample (drives the resonance OTA)
    y4: f32,
    /// the two OTA scales (volts), kept as fields so measurements can try other parts
    s_stage: [f32; 4],
    s_fb: f32,
}

impl Ir3109 {
    pub fn new() -> Self {
        Ir3109 { s: [0.0; 4], d: [0.0; 4], y4: 0.0, s_stage: [S_STAGE; 4], s_fb: S_FB }
    }

    /// How early the first stage rounds off, as a share of the part value. With resonance up,
    /// the reference's first stage clips hard against the fed-back signal, which carves the
    /// dip above the resonance peak; with resonance down it stays clean.
    pub fn set_first_stage(&mut self, share: f32) {
        self.s_stage[0] = S_STAGE * share;
    }

    /// `x`: input in volts. `g`: tan(pi fc / sr), where fc = gm / (2 pi C) is set by the
    /// exponential converter's current. `k`: resonance loop gain (the RES current into the BA662).
    #[inline]
    pub fn process(&mut self, x: f32, g: f32, k: f32) -> f32 {
        let mut a = [0.0f32; 4];
        let mut b = [0.0f32; 4];
        for i in 0..4 {
            let gt = g * tanh_ratio(self.d[i] / self.s_stage[i]);
            a[i] = gt / (1.0 + gt);
            b[i] = self.s[i] / (1.0 + gt);
        }
        // the four stages in a row: y4 = A * u + B
        let (mut aa, mut bb) = (1.0f32, 0.0f32);
        for i in 0..4 {
            aa *= a[i];
            bb = a[i] * bb + b[i];
        }
        // resonance: BA662 output = k * S_FB * tanh(y4 / S_FB), summed into the input node (R5 47k)
        let kf = k * tanh_ratio(self.y4 / self.s_fb);
        let u = (x - kf * bb) / (1.0 + kf * aa);
        let mut inp = u;
        for i in 0..4 {
            let y = a[i] * inp + b[i];
            self.d[i] = inp - y;
            self.s[i] = 2.0 * y - self.s[i];
            inp = y;
        }
        self.y4 = inp;
        inp
    }
}

// ------------------------------------------------------------------ BA662 VCA

/// The VCA sees the filter through R38 56k + VR4 (20k, mid) into R40 470 ohm.
const BETA_VCA: f32 = 470.0 / (56_000.0 + 10_000.0 + 470.0);
pub const S_VCA: f32 = 2.0 * VT / BETA_VCA;

/// BA662 as a VCA: the control current sets the gain, the input pair rounds off big signals.
#[inline]
pub fn ba662_vca(v: f32, gain: f32) -> f32 {
    gain * S_VCA * (v / S_VCA).tanh()
}

// ------------------------------------------------------------------ RC and Sallen-Key filters

/// A single RC pole.
#[derive(Clone, Copy, Default)]
pub struct Rc {
    y: f32,
}

impl Rc {
    #[inline]
    pub fn lp(&mut self, x: f32, coef: f32) -> f32 {
        self.y += (x - self.y) * coef;
        self.y
    }
    pub fn coef(r: f32, c: f32, sr: f32) -> f32 {
        1.0 - (-2.0 * PI * rc_hz(r, c) / sr).exp()
    }
}

/// Unity-gain Sallen-Key low-pass (an emitter follower with two resistors and two caps).
#[derive(Clone, Copy, Default)]
pub struct SallenKey {
    ic1: f32,
    ic2: f32,
}

/// Corner and damping of a Sallen-Key stage, worked out from its parts.
#[derive(Clone, Copy)]
pub struct SkCoefs {
    g: f32,
    k: f32,
}

impl SkCoefs {
    /// `c_fb`: the capacitor back to the follower's output, `c_gnd`: the one to ground.
    pub fn new(r1: f32, r2: f32, c_fb: f32, c_gnd: f32, sr: f32) -> Self {
        let w0 = 1.0 / (r1 * r2 * c_fb * c_gnd).sqrt();
        let q = (r1 * r2 * c_fb * c_gnd).sqrt() / ((r1 + r2) * c_gnd);
        let fc = (w0 / (2.0 * PI)).min(0.45 * sr);
        SkCoefs { g: (PI * fc / sr).tan(), k: 1.0 / q }
    }
}

impl SallenKey {
    #[inline]
    pub fn lp(&mut self, x: f32, c: &SkCoefs) -> f32 {
        let a1 = 1.0 / (1.0 + c.g * (c.g + c.k));
        let a2 = c.g * a1;
        let a3 = c.g * a2;
        let v3 = x - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        v2
    }
}

// ------------------------------------------------------------------ MN3009 bucket brigade

/// MN3009: 256 stages, so the delay is 256 / (2 * clock) = 128 / clock.
pub const BBD_STAGES: usize = 256;
const SLOTS: usize = BBD_STAGES / 2;
/// charge left behind at every transfer (bucket-brigade transfer inefficiency)
const TRANSFER_LOSS: f32 = 1e-4;

/// The bucket-brigade chip, clocked by its MN3101 at its own rate (23-85 kHz here),
/// not at the audio rate: it takes a sample of the input at each clock, passes it
/// along the buckets, and holds each output sample until the next clock.
pub struct Mn3009 {
    buckets: [f32; SLOTS],
    idx: usize,
    /// time to the next clock edge, in audio samples
    to_tick: f32,
    /// the two output pins (7 and 8) carry neighbouring samples; R18/R19 3.3k add them
    out_a: f32,
    out_b: f32,
    prev_in: f32,
}

impl Mn3009 {
    pub fn new() -> Self {
        Mn3009 { buckets: [0.0; SLOTS], idx: 0, to_tick: 0.0, out_a: 0.0, out_b: 0.0, prev_in: 0.0 }
    }

    /// One audio sample. `clock_per_sample` = clock frequency / audio rate.
    /// Returns the output averaged over the sample, as the following RC filter sees it.
    #[inline]
    pub fn process(&mut self, x: f32, clock_per_sample: f32) -> f32 {
        let step = 1.0 / clock_per_sample.max(0.05);
        let mut t = 0.0f32;
        let mut acc = 0.0f32;
        while self.to_tick <= 1.0 - t {
            // hold the current output until this clock edge
            t += self.to_tick;
            acc += self.to_tick * 0.5 * (self.out_a + self.out_b);
            // clock edge: the oldest bucket reaches the output, the input is sampled
            let input = self.prev_in + (x - self.prev_in) * t;
            let oldest = self.buckets[self.idx];
            self.out_b = self.out_a;
            // a little charge from the bucket before always comes along
            self.out_a = oldest * (1.0 - BBD_STAGES as f32 * TRANSFER_LOSS) + self.out_b * (BBD_STAGES as f32 * TRANSFER_LOSS);
            self.buckets[self.idx] = input;
            self.idx = (self.idx + 1) % SLOTS;
            self.to_tick = step;
        }
        let rest = 1.0 - t;
        acc += rest * 0.5 * (self.out_a + self.out_b);
        self.to_tick -= rest;
        self.prev_in = x;
        acc
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_values_give_the_expected_corners() {
        // chorus board: BBD input filter R15 10k / C7 2.2 nF
        assert!((rc_hz(10e3, 2.2e-9) - 7234.0).abs() < 10.0);
        // first output filter R21/R22 22k, C9 820 pF, C8 680 pF: about 9.7 kHz, Q 0.55
        let q = (22e3f32 * 22e3 * 820e-12 * 680e-12).sqrt() / (44e3 * 680e-12);
        assert!((q - 0.549).abs() < 0.01);
        // filter stage corner from 240 pF needs about 0.15 uS per 100 Hz... just sanity of S values
        assert!(S_STAGE > 6.0 && S_STAGE < 6.7);
        assert!(S_FB > 3.3 && S_FB < 3.7);
        // control current an IR3109 stage needs for 20 kHz with 240 pF: gm = 2 pi fc C, I = 2 Vt gm
        let i_abc = 2.0 * VT * 2.0 * PI * 20_000.0 * C_STAGE;
        assert!(i_abc > 1e-6 && i_abc < 1e-3, "{i_abc}");
    }

    #[test]
    fn bbd_delays_by_128_clocks() {
        let mut b = Mn3009::new();
        let sr = 48000.0;
        let clock = 32000.0; // 4 ms
        let mut first = None;
        for n in 0..1000 {
            let x = if n == 10 { 1.0 } else { 0.0 };
            let y = b.process(x, clock / sr);
            if y > 0.2 && first.is_none() {
                first = Some(n);
            }
        }
        let d = (first.unwrap() - 10) as f32 / sr;
        assert!((d - 128.0 / clock).abs() < 0.0003, "delay {d}");
    }
}
