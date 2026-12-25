//! Effects after the chorus board: a drive stage (overdrive or distortion), a stereo echo
//! and a reverb. All curves were measured on a reference synth (see the notes beside them).

use crate::dsp::lut;
use crate::params::Params;

/// The drive adds a saturated copy to the clean signal: y = x + c * (f(g x + b) - f(b)).
/// drive depth -> (g, b, c), fitted to the measured harmonics of a quiet tone (+3.6 / +5.8 /
/// +18.8 dB at 25 / 50 / 100 %) and to loud notes and chords, which hardly get louder (+1.3 and
/// +0.5 dB at 50 %)
const OD: [(f32, f32, f32, f32); 4] = [
    (0.0, 20.0, 0.80, 0.02), (0.25, 28.5, 0.80, 0.045), (0.5, 28.5, 0.75, 0.083), (1.0, 43.3, 0.80, 0.632),
];
/// distortion: +4.2 / +12 / +13.8 dB on the quiet tone, hard clipping in the copy
const DS: [(f32, f32, f32, f32); 4] = [
    (0.0, 6.0, 0.55, 0.05), (0.25, 8.1, 0.55, 0.096), (0.5, 12.3, 0.30, 0.301), (1.0, 65.8, 0.80, 0.31),
];

/// how much more headroom the saturated copy has than in the first fit (same gain for quiet
/// signals): quiet high notes get much louder without clipping, as on the reference
const DRIVE_ROOM: f32 = 4.0;

/// unsynced echo time (s) for the TIME knob
const ECHO_T: [(f32, f32); 8] = [
    (0.0, 0.005), (0.125, 0.038), (0.25, 0.078), (0.375, 0.130), (0.5, 0.202), (0.625, 0.290), (0.75, 0.414), (1.0, 0.8),
];
/// synced echo time (s) at 120 BPM
const ECHO_SYNC_T: [(f32, f32); 9] = [
    (0.0, 0.0625), (0.125, 0.094), (0.25, 0.168), (0.375, 0.252), (0.5, 0.376), (0.625, 0.668), (0.75, 1.0),
    (0.875, 1.502), (1.0, 2.0),
];
/// each echo is about 7.3 dB below the one before
const ECHO_FB: f32 = 0.43;

/// reverb time (RT60 s) at TIME 0 / 50 / 100 % for ambience, room, hall 1, hall 2, plate, modulated
const RT60: [[f32; 3]; 6] = [
    [0.24, 0.38, 6.5], [0.14, 0.49, 2.3], [0.26, 1.12, 5.3], [0.27, 1.17, 5.0], [0.27, 1.36, 7.4], [0.27, 1.36, 5.9],
];
/// how much longer our tank has to be told to ring to match those times (damping eats some)
const RT_FIX: [[f32; 3]; 6] = [
    [1.0, 1.0, 1.64], [1.0, 0.96, 1.25], [1.0, 1.18, 1.37], [1.0, 1.0, 1.17], [1.0, 1.14, 1.2], [1.0, 1.1, 1.2],
];
/// output level per type and time (dB): the reference keeps its tail at about -13.5 dB under
/// the dry peak whatever the time, so short settings need more gain
const WET_DB: [[f32; 3]; 6] = [
    [-20.0, 8.0, 10.1], [-5.0, 2.4, 0.0], [20.5, 9.1, 7.0], [19.0, 8.4, 4.7], [22.0, 8.8, 5.8], [16.8, 4.7, 1.5],
];
/// (room size, damping, pre-delay s) per reverb type
const ROOM: [(f32, f32, f32); 6] = [
    (0.45, 0.45, 0.002), (0.6, 0.4, 0.006), (1.0, 0.3, 0.018), (1.1, 0.25, 0.025), (0.8, 0.15, 0.004), (0.9, 0.2, 0.012),
];

fn lut4(x: f32, t: &[(f32, f32, f32, f32); 4]) -> (f32, f32, f32) {
    let pre: Vec<(f32, f32)> = t.iter().map(|r| (r.0, r.1.ln())).collect();
    let bias: Vec<(f32, f32)> = t.iter().map(|r| (r.0, r.2)).collect();
    let mix: Vec<(f32, f32)> = t.iter().map(|r| (r.0, r.3.ln())).collect();
    (lut(x, &pre).exp(), lut(x, &bias), lut(x, &mix).exp())
}

fn log_lut(x: f32, t: &[(f32, f32)]) -> f32 {
    let l: Vec<(f32, f32)> = t.iter().map(|&(a, b)| (a, b.ln())).collect();
    lut(x, &l).exp()
}

#[inline]
fn hard(u: f32) -> f32 {
    u.clamp(-1.0, 1.0) * 0.7 + 0.3 * u.tanh()
}

struct Comb {
    buf: Vec<f32>,
    len: usize,
    i: usize,
    store: f32,
}

impl Comb {
    fn new(max: usize) -> Self {
        Comb { buf: vec![0.0; max + 1], len: max, i: 0, store: 0.0 }
    }
    #[inline]
    fn process(&mut self, x: f32, fb: f32, damp: f32) -> f32 {
        if self.i >= self.len {
            self.i = 0;
        }
        let out = self.buf[self.i];
        self.store = out * (1.0 - damp) + self.store * damp;
        self.buf[self.i] = x + self.store * fb;
        self.i += 1;
        out
    }
}

struct Allpass {
    buf: Vec<f32>,
    len: usize,
    i: usize,
}

impl Allpass {
    fn new(max: usize) -> Self {
        Allpass { buf: vec![0.0; max + 1], len: max, i: 0 }
    }
    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        if self.i >= self.len {
            self.i = 0;
        }
        let b = self.buf[self.i];
        self.buf[self.i] = x + b * 0.5;
        self.i += 1;
        b - x
    }
}

const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const APS: [usize; 4] = [556, 441, 341, 225];
const SPREAD: usize = 23;
const MAX_ROOM: f32 = 1.1;

pub struct Fx {
    sr: f32,
    // drive: its input first goes through two high-passes (treble is driven harder)
    dc_out: f32,
    emph: [f32; 2],
    // flanger
    flange: Vec<f32>,
    flange_i: usize,
    flange_phase: f32,
    flange_fb: f32,
    // echo
    echo: [Vec<f32>; 2],
    echo_i: usize,
    echo_lp: [f32; 2],
    // reverb
    combs: [Vec<Comb>; 2],
    aps: [Vec<Allpass>; 2],
    pre: Vec<f32>,
    pre_i: usize,
    room_type: u8,
    mod_phase: f32,
}

impl Fx {
    pub fn new(sr: f32) -> Self {
        let scale = sr / 44100.0;
        let echo_len = (2.2 * sr) as usize;
        let mk_combs = |side: usize| {
            COMBS.iter().map(|&c| Comb::new((((c + side * SPREAD) as f32) * scale * MAX_ROOM) as usize + 8)).collect()
        };
        let mk_aps = |side: usize| {
            APS.iter().map(|&c| Allpass::new((((c + side * SPREAD) as f32) * scale) as usize + 1)).collect()
        };
        let mut fx = Fx {
            sr,
            dc_out: 0.0,
            emph: [0.0; 2],
            flange: vec![0.0; (0.02 * sr) as usize],
            flange_i: 0,
            flange_phase: 0.0,
            flange_fb: 0.0,
            echo: [vec![0.0; echo_len], vec![0.0; echo_len]],
            echo_i: 0,
            echo_lp: [0.0; 2],
            combs: [mk_combs(0), mk_combs(1)],
            aps: [mk_aps(0), mk_aps(1)],
            pre: vec![0.0; (0.05 * sr) as usize],
            pre_i: 0,
            room_type: 255,
            mod_phase: 0.0,
        };
        fx.set_room(2);
        fx
    }

    fn set_room(&mut self, kind: u8) {
        if kind == self.room_type {
            return;
        }
        self.room_type = kind;
        let size = ROOM[kind as usize].0;
        let scale = self.sr / 44100.0;
        for side in 0..2 {
            for (k, c) in self.combs[side].iter_mut().enumerate() {
                c.len = ((((COMBS[k] + side * SPREAD) as f32) * scale * size) as usize).clamp(16, c.buf.len() - 1);
                c.i %= c.len;
            }
        }
    }

    /// Per-block settings worked out once.
    pub fn coefs(&mut self, p: &Params, tempo: f32) -> FxCoefs {
        let sr = self.sr;
        let (pre, bias, sat) = match p.drive {
            1 => lut4(p.drive_amt, &OD),
            2 => lut4(p.drive_amt, &DS),
            _ => (1.0, 0.0, 0.0),
        };
        // the tone knob below the middle pushes the level up (measured +7.3 / +11.1 dB at 0)
        // (overdrive at 50 %: +6.9 dB at tone 2.5, +10.9 dB at 0; at 100 % only +7.3 dB at 0)
        let top = if p.drive == 2 { 11.1 } else { lut(p.drive_amt, &[(0.5, 10.9), (1.0, 7.3)]) };
        let tone_db = (1.0 - 2.0 * p.drive_tone).max(0.0).powf(0.7) * top;
        let echo_s = if p.dly_sync {
            log_lut(p.dly_time, &ECHO_SYNC_T) * 120.0 / tempo.clamp(30.0, 300.0)
        } else {
            log_lut(p.dly_time, &ECHO_T)
        };
        let echo_n = (echo_s * sr).clamp(1.0, self.echo[0].len() as f32 - 2.0);
        let kind = p.rev_type.min(5);
        self.set_room(kind);
        let rt = RT60[kind as usize];
        let fix = RT_FIX[kind as usize];
        let wdb = WET_DB[kind as usize];
        let rt = [rt[0] * fix[0], rt[1] * fix[1], rt[2] * fix[2]];
        let rt60 = if p.rev_time < 0.5 {
            log_lut(p.rev_time, &[(0.0, rt[0]), (0.5, rt[1])])
        } else {
            log_lut(p.rev_time, &[(0.5, rt[1]), (1.0, rt[2])])
        };
        let wet_db = lut(p.rev_time, &[(0.0, wdb[0]), (0.5, wdb[1]), (1.0, wdb[2])]);
        let (_, damp, pre_s) = ROOM[kind as usize];
        let mean_len = self.combs[0].iter().map(|c| c.len).sum::<usize>() as f32 / 8.0;
        let fb = 10f32.powf(-3.0 * mean_len / sr / rt60).min(0.995);
        FxCoefs {
            drive: p.drive,
            pre,
            bias,
            sat,
            post: 10f32.powf(tone_db / 20.0),
            echo_n,
            echo_wet: if p.dly_lvl < 0.005 || !matches!(p.dly_mode, 0 | 1 | 5) { 0.0 } else { 0.93 * p.dly_lvl },
            echo_pan: p.dly_mode == 1,
            flange_mix: if p.dly_mode == 4 { p.dly_lvl.max(0.3) } else { 0.0 },
            emph_a: [
                (-2.0 * std::f32::consts::PI * 60.0 / sr).exp(),
                (-2.0 * std::f32::consts::PI * 450.0 / sr).exp(),
            ],
            rev_wet: if p.rev_lvl < 0.005 { 0.0 } else { p.rev_lvl.powf(2.64) * REV_GAIN * 10f32.powf(wet_db / 20.0) },
            rev_fb: fb,
            rev_damp: damp,
            rev_pre: ((pre_s * sr) as usize).clamp(1, self.pre.len() - 1),
            rev_mod: kind == 5,
            dc: 1.0 - (-2.0 * std::f32::consts::PI * 12.0 / sr).exp(),
            echo_lp: 1.0 - (-2.0 * std::f32::consts::PI * 7000.0 / sr).exp(),
        }
    }

    /// The drive stage (it takes the chorus's place).
    #[inline]
    pub fn drive(&mut self, x: f32, c: &FxCoefs) -> f32 {
        // only the saturated copy is pre-emphasised (two one-pole high-passes at 60 and
        // 450 Hz): measured drive gain against pitch -2.5 dB at 65 Hz (the copy's phase works
        // against the clean signal there), +14.7 at 262 and +21.4 dB at 1 kHz, while loud
        // notes and chords, carried by the clean path, hardly get louder
        let mut xe = x * 8.5;
        for k in 0..2 {
            self.emph[k] = c.emph_a[k] * self.emph[k] + (1.0 - c.emph_a[k]) * xe;
            xe -= self.emph[k];
        }
        let u = c.pre / DRIVE_ROOM * xe + c.bias;
        let y = x + c.sat * DRIVE_ROOM * if c.drive == 2 { hard(u) - hard(c.bias) } else { u.tanh() - c.bias.tanh() };
        // the bias leaves a little DC behind on loud notes: a slow high-pass takes it out
        self.dc_out += (y - self.dc_out) * c.dc;
        (y - self.dc_out) * c.post
    }

    /// The flanger of the delay section (mono, a short swept delay with feedback).
    #[inline]
    pub fn flanger(&mut self, l: f32, r: f32, c: &FxCoefs) -> (f32, f32) {
        if c.flange_mix <= 0.0 {
            return (l, r);
        }
        let x = 0.5 * (l + r);
        let n = self.flange.len();
        self.flange_phase = (self.flange_phase + 0.45 / self.sr).fract();
        let tri = 1.0 - 4.0 * (self.flange_phase - 0.5).abs();
        let d = (3.2e-3 + 2.6e-3 * tri) * self.sr;
        let pos = self.flange_i as f32 - d + n as f32;
        let a = pos.floor();
        let t = pos - a;
        let a = a as usize % n;
        let w = self.flange[a] * (1.0 - t) + self.flange[(a + 1) % n] * t;
        self.flange_fb = w;
        self.flange[self.flange_i] = x + 0.6 * self.flange_fb;
        self.flange_i = (self.flange_i + 1) % n;
        let y = (x + c.flange_mix * w) * 1.1;
        (y, y)
    }

    #[inline]
    pub fn echo(&mut self, l: f32, r: f32, c: &FxCoefs) -> (f32, f32) {
        let (mut l, mut r) = (l, r);
        if c.echo_wet > 0.0 {
            let len = self.echo[0].len();
            let read = |buf: &Vec<f32>, i: usize, d: f32| {
                let pos = i as f32 - d + len as f32;
                let a = pos.floor();
                let t = pos - a;
                let a = a as usize % len;
                buf[a] * (1.0 - t) + buf[(a + 1) % len] * t
            };
            let i = self.echo_i;
            if c.echo_pan {
                // one loop, tapped at half the time for the right side: echoes go R, L, R, L ...
                let tl = read(&self.echo[0], i, c.echo_n);
                let tr = read(&self.echo[0], i, c.echo_n * 0.5);
                self.echo_lp[0] += (tl - self.echo_lp[0]) * c.echo_lp;
                self.echo[0][i] = 0.5 * (l + r) + self.echo_lp[0] * ECHO_FB;
                let g = c.echo_wet * 1.72;
                l += tl * g;
                r += tr * g;
            } else {
                let tl = read(&self.echo[0], i, c.echo_n);
                let tr = read(&self.echo[1], i, c.echo_n);
                self.echo_lp[0] += (tl - self.echo_lp[0]) * c.echo_lp;
                self.echo_lp[1] += (tr - self.echo_lp[1]) * c.echo_lp;
                self.echo[0][i] = l + self.echo_lp[0] * ECHO_FB;
                self.echo[1][i] = r + self.echo_lp[1] * ECHO_FB;
                l += tl * c.echo_wet;
                r += tr * c.echo_wet;
            }
            self.echo_i = (i + 1) % len;
        }
        (l, r)
    }

    #[inline]
    pub fn reverb(&mut self, l: f32, r: f32, c: &FxCoefs) -> (f32, f32) {
        let (mut l, mut r) = (l, r);
        if c.rev_wet > 0.0 {
            let x = (l + r) * 0.5;
            let n = self.pre.len();
            let rd = (self.pre_i + n - c.rev_pre) % n;
            let xin = self.pre[rd] * 0.015;
            self.pre[self.pre_i] = x;
            self.pre_i = (self.pre_i + 1) % n;
            let mut fb = c.rev_fb;
            if c.rev_mod {
                // the modulated type breathes a little
                self.mod_phase = (self.mod_phase + 0.6 / self.sr).fract();
                fb *= 1.0 - 0.002 * (std::f32::consts::TAU * self.mod_phase).sin().abs();
            }
            let mut out = [0.0f32; 2];
            for side in 0..2 {
                let mut s = 0.0;
                for comb in self.combs[side].iter_mut() {
                    s += comb.process(xin, fb, c.rev_damp);
                }
                for ap in self.aps[side].iter_mut() {
                    s = ap.process(s);
                }
                out[side] = s;
            }
            l += out[0] * c.rev_wet;
            r += out[1] * c.rev_wet;
        }
        (l, r)
    }
}

/// reverb output scale, set so the tail sits where the reference's does
const REV_GAIN: f32 = 1.0;

pub struct FxCoefs {
    pub drive: u8,
    pre: f32,
    bias: f32,
    sat: f32,
    post: f32,
    echo_n: f32,
    echo_wet: f32,
    echo_pan: bool,
    flange_mix: f32,
    emph_a: [f32; 2],
    rev_wet: f32,
    rev_fb: f32,
    rev_damp: f32,
    rev_pre: usize,
    rev_mod: bool,
    dc: f32,
    echo_lp: f32,
}
