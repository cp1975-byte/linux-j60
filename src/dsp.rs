//! The sound engine: 6 voices with an oscillator (saw, pulse, sub, noise),
//! a 4-pole resonant low-pass filter, envelope, amplifier, LFO, arpeggiator,
//! a global high-pass and a stereo bucket-brigade chorus. The filter, VCA and chorus
//! are simulated part by part from the service notes (see circuit.rs).

use crate::circuit::{ba662_vca, Ir3109, Mn3009, Rc, SallenKey, SkCoefs, BBD_STAGES};
use crate::fx::Fx;
use crate::params::{Global, Params};
use std::f32::consts::PI;

pub const VOICES: usize = 6;

/// Volts at the filter input for a full sawtooth (the waveform mix through R37 15k and
/// R14 10k into the input divider); sets how hard the OTA stages are driven.
const VCF_IN: f32 = 4.0;
/// output trim that keeps the levels matched to the reference synth
const VCF_TRIM: f32 = 0.886;

#[derive(Clone, Copy, Debug)]
pub enum Event {
    /// note, velocity (1..127)
    NoteOn(u8, u8),
    NoteOff(u8),
    /// -1..1
    Bend(f32),
    /// 0..1
    ModWheel(f32),
    Hold(bool),
    LfoTrigger(bool),
    /// KEY TRANSPOSE button: on = the next key sets the transposition, off = back to normal
    KeyTranspose(bool),
    AllNotesOff,
}

#[inline]
fn polyblep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

/// Piecewise-linear lookup through measured points (x ascending).
pub(crate) fn lut(x: f32, pts: &[(f32, f32)]) -> f32 {
    if x <= pts[0].0 {
        return pts[0].1;
    }
    for w in pts.windows(2) {
        if x <= w[1].0 {
            let t = (x - w[0].0) / (w[1].0 - w[0].0);
            return w[0].1 + t * (w[1].1 - w[0].1);
        }
    }
    pts[pts.len() - 1].1
}

// Curves measured against the reference synth rendered in Reaper (see tests).
/// slider -> seconds for the attack to reach 90 %
pub(crate) const ATTACK_T90: [(f32, f32); 5] = [(0.0, 0.001), (0.25, 0.0135), (0.5, 0.170), (0.75, 0.645), (1.0, 2.43)];
/// slider -> seconds for decay / release to fall by 20 dB (the 100 % point is extrapolated)
pub(crate) const FALL_T20: [(f32, f32); 5] = [(0.0, 0.004), (0.25, 0.068), (0.5, 0.465), (0.75, 1.51), (1.0, 6.0)];
/// cutoff slider -> log2(cutoff Hz) at C4 (key follow pivots there).
/// Measured from the pitch the reference synth's filter sings at (resonance 100 %, no key follow);
/// the two ends come from fitting the harmonics of a sawtooth.
pub(crate) const CUTOFF_OCT: [(f32, f32); 11] = [
    (0.0, 3.17), (0.1, 4.29), (0.25, 5.89), (0.35, 7.46), (0.4, 8.35), (0.45, 9.27),
    (0.5, 10.2), (0.55, 11.06), (0.65, 12.8), (0.7, 13.75), (1.0, 15.0),
];
/// resonance slider -> ladder feedback, fitted to the reference synth: the resonance peak
/// (noise through the filter) rises to about +8 dB by 50 %, and with no oscillator playing
/// the filter starts to sing on its own at about 75 % (measured onset 0.74).
/// resonance slider -> how early the filter's first stage rounds off (share of the part value)
const FIRST_STAGE: [(f32, f32); 5] = [(0.0, 1.0), (0.25, 0.45), (0.5, 0.26), (0.75, 0.2), (1.0, 0.5)];
const RES_K: [(f32, f32); 9] = [
    (0.0, 0.0), (0.25, 1.6), (0.5, 2.4), (0.65, 3.0), (0.72, 3.85), (0.74, 4.0), (0.8, 4.03), (0.9, 4.05), (1.0, 4.07),
];
/// DCO LFO slider -> vibrato depth in +- semitones
const VIB_ST: [(f32, f32); 4] = [(0.0, 0.0), (0.25, 0.26), (0.5, 1.03), (1.0, 8.68)];
/// VCA level slider -> gain in dB relative to the 50 % position
const VCA_DB: [(f32, f32); 12] = [
    (0.02, -33.0), (0.05, -24.9), (0.1, -18.3), (0.15, -14.6), (0.2, -11.5), (0.25, -8.9), (0.3, -6.8), (0.4, -3.2),
    (0.5, 0.0), (0.6, 2.7), (0.75, 6.5), (1.0, 11.8),
];
/// saw / pulse level knob -> dB relative to full (measured; 68 % is the classic "on" setting)
const WAVE_DB: [(f32, f32); 6] = [(0.0, -100.0), (0.1, -27.8), (0.25, -19.9), (0.5, -13.9), (0.678, -7.8), (1.0, 0.0)];
/// portamento knob -> glide time constant (s), measured in solo mode
const GLIDE_TAU: [(f32, f32); 6] = [(0.0, 0.0), (0.1, 0.019), (0.25, 0.06), (0.5, 0.2), (0.75, 0.48), (1.0, 1.0)];
/// unison: each voice a few cents off the others (semitones)
const UNISON_SPREAD: [f32; VOICES] = [-0.07, 0.042, -0.014, 0.014, -0.042, 0.07];

/// level against velocity at full VCA sensitivity (measured: +6.7 dB at 127, -11.9 at 64,
/// -25.6 at 32, -58 at 1); lower sensitivities mix this with a fixed level
fn vel_gain(v: f32) -> f32 {
    const PTS: [(f32, f32); 4] = [(1.0, 0.0013), (32.0, 0.051), (64.0, 0.258), (127.0, 2.16)];
    let l: Vec<(f32, f32)> = PTS.iter().map(|&(a, b)| (a, b.ln())).collect();
    lut(v * 127.0, &l).exp()
}

fn wave_gain(x: f32) -> f32 {
    if x < 0.005 { 0.0 } else { 10f32.powf(lut(x, &WAVE_DB) / 20.0) }
}

#[inline]
pub(crate) fn lut_log(x: f32, pts: &[(f32, f32)]) -> f32 {
    let logs: Vec<(f32, f32)> = pts.iter().map(|&(a, b)| (a, b.ln())).collect();
    lut(x, &logs).exp()
}

/// Output stage: clean up to 0.8, then a smooth knee that never passes 1.0.
#[inline]
fn knee(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.8 {
        x
    } else {
        x.signum() * (0.8 + 0.2 * soft((a - 0.8) / 0.2))
    }
}

#[inline]
fn soft(x: f32) -> f32 {
    // cheap tanh-like curve
    let x = x.clamp(-3.0, 3.0);
    x * (27.0 + x * x) / (27.0 + 9.0 * x * x)
}

struct Rng(u32);
impl Rng {
    fn next(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Idle,
    Attack,
    Decay,
    Release,
}

#[derive(Clone, Copy)]
struct EnvCoefs {
    a: f32,
    d: f32,
    s: f32,
    r: f32,
}

#[derive(Clone, Copy)]
struct Env {
    stage: Stage,
    v: f32,
}

impl Env {
    #[inline]
    fn step(&mut self, c: &EnvCoefs) -> f32 {
        match self.stage {
            Stage::Idle => {}
            Stage::Attack => {
                // attack aims past the top and stops there (an RC charging towards a higher voltage)
                self.v += (1.25 - self.v) * c.a;
                if self.v >= 1.0 {
                    self.v = 1.0;
                    self.stage = Stage::Decay;
                }
            }
            Stage::Decay => self.v += (c.s - self.v) * c.d,
            Stage::Release => {
                self.v += (0.0 - self.v) * c.r;
                if self.v < 1e-5 {
                    self.v = 0.0;
                    self.stage = Stage::Idle;
                }
            }
        }
        self.v
    }
}

struct Voice {
    note: u8,
    gate: bool,
    env: Env,
    env2: Env,
    gate_amp: f32,
    phase: f32,
    sub_state: f32,
    filter: Ir3109,
    /// the DCO's charging current (KCV), held on a capacitor: it follows the pitch a moment late
    kcv: f32,
    age: u64,
    drift: f32,
    drift_target: f32,
    rng: Rng,
    /// fixed part tolerances of this voice (-1..1), scaled by the CONDITION knob:
    /// tuning, cutoff, envelope speed, amplifier gain
    tol: [f32; 4],
    /// set on a new note, so a self-oscillating filter can start ringing at once
    fresh: bool,
    /// how hard the key was struck (0..1)
    vel: f32,
    /// the pitch actually playing (semitones, gliding towards `note`; below 0 = not set yet)
    pitch: f32,
    /// unison offset (semitones)
    detune: f32,
}

impl Voice {
    fn new(seed: u32) -> Self {
        let mut rng = Rng(0x9E37_79B9 ^ (seed.wrapping_mul(2_654_435_761)));
        let tol = [rng.next(), rng.next(), rng.next(), rng.next()];
        Voice {
            note: 60,
            gate: false,
            env: Env { stage: Stage::Idle, v: 0.0 },
            env2: Env { stage: Stage::Idle, v: 0.0 },
            gate_amp: 0.0,
            phase: (seed as f32 * 0.137).fract(),
            sub_state: 1.0,
            filter: Ir3109::new(),
            kcv: 0.0,
            age: 0,
            drift: 0.0,
            drift_target: 0.0,
            rng,
            tol,
            fresh: false,
            vel: 1.0,
            pitch: -1.0,
            detune: 0.0,
        }
    }
    fn busy(&self) -> bool {
        self.env.stage != Stage::Idle || self.env2.stage != Stage::Idle || self.gate_amp > 1e-4
    }
    fn on(&mut self, note: u8, age: u64, vel: f32) {
        self.note = note;
        self.vel = vel;
        self.gate = true;
        self.env.stage = Stage::Attack;
        self.env2.stage = Stage::Attack;
        self.age = age;
        self.fresh = true;
    }
    fn off(&mut self) {
        if self.gate {
            self.gate = false;
            for e in [&mut self.env, &mut self.env2] {
                if e.stage != Stage::Idle {
                    e.stage = Stage::Release;
                }
            }
        }
    }
}

/// The chorus board (service notes page 11), part by part:
/// C6/R14 coupling, R15 10k + C7 2.2 nF input filter, an MN3009 per side clocked by its
/// MN3101 (the two clocks swept by opposite triangles), the two output pins summed by
/// R18/R19 3.3k into C10 2.2 nF, then two Sallen-Key stages (R21/R22 22k with C9 820 pF /
/// C8 680 pF, and R24/R26 22k with C11 1.8 nF / C13 270 pF). The dry signal goes through
/// its own Sallen-Key (22k/22k, 1.8 nF / 270 pF) to the output mixer IC8.
struct Chorus {
    phase: f32,
    pre: Rc,
    bbd: [Mn3009; 2],
    ripple: [Rc; 2],
    sk1: [SallenKey; 2],
    sk2: [SallenKey; 2],
    dry: SallenKey,
    inv_sr: f32,
}

/// Per-block chorus settings.
struct ChorusCoefs {
    on: bool,
    rate: f32,
    depth: f32,
    together: bool,
    dry: f32,
    wet: f32,
    hiss: f32,
    pre: f32,
    ripple: f32,
    sk1: SkCoefs,
    sk2: SkCoefs,
}

impl ChorusCoefs {
    fn new(mode: u8, depth: f32, mix: f32, noise: f32, sr: f32) -> Self {
        let (rate, d) = match mode {
            // measured on the reference chorus (triangle, left/right opposite)
            1 => (0.479, 2.0e-3),
            2 => (0.820, 2.0e-3),
            3 => (9.2, 0.145e-3),
            _ => (0.0, 0.0),
        };
        ChorusCoefs {
            on: mode != 0,
            rate,
            depth: d * depth,
            together: mode == 3,
            dry: (2.0 * (1.0 - mix)).min(1.0),
            wet: (2.0 * mix).min(1.0),
            hiss: 0.004 * noise * noise,
            pre: Rc::coef(10e3, 2.2e-9, sr),
            ripple: Rc::coef(1.65e3, 2.2e-9, sr),
            sk1: SkCoefs::new(22e3, 22e3, 820e-12, 680e-12, sr),
            sk2: SkCoefs::new(22e3, 22e3, 1.8e-9, 270e-12, sr),
        }
    }
}

impl Chorus {
    fn process(&mut self, mono: f32, c: &ChorusCoefs, hiss: [f32; 2]) -> (f32, f32) {
        if !c.on {
            return (mono, mono);
        }
        let x = self.pre.lp(mono, c.pre);
        // the delay chips clip softly when pushed
        let x = soft(x * 1.2) / 1.2;
        self.phase += c.rate * self.inv_sr;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        let ctri = 1.0 - 4.0 * (self.phase - 0.5).abs();
        let mut wet_out = [0.0f32; 2];
        for side in 0..2 {
            // I and II sweep the two sides in opposite directions; I+II moves both together
            let sign = if side == 0 || c.together { 1.0 } else { -1.0 };
            let delay = 3.5e-3 + sign * ctri * c.depth;
            // MN3101 clock for this delay: 256 stages / (2 x clock)
            let clock = (BBD_STAGES as f32 / 2.0) / delay;
            let w = self.bbd[side].process(x, clock * self.inv_sr);
            // the chips hiss; the hiss goes through the output filters too
            let w = self.ripple[side].lp(w + hiss[side] * c.hiss, c.ripple);
            let w = self.sk1[side].lp(w, &c.sk1);
            wet_out[side] = self.sk2[side].lp(w, &c.sk2);
        }
        let d = self.dry.lp(mono, &c.sk2);
        // output mixer IC8: dry x2.13 (100k/47k), wet x2.56 (100k/39k), so the wet side
        // is 1.6 dB louder; wet alone measures +1.9 dB over the input on the reference synth
        (d * c.dry * 1.04 + wet_out[0] * c.wet * 1.29, d * c.dry * 1.04 + wet_out[1] * c.wet * 1.29)
    }

    fn new(sr: f32) -> Self {
        Chorus {
            inv_sr: 1.0 / sr,
            phase: 0.0,
            pre: Rc::default(),
            bbd: [Mn3009::new(), Mn3009::new()],
            ripple: [Rc::default(); 2],
            sk1: [SallenKey::default(); 2],
            sk2: [SallenKey::default(); 2],
            dry: SallenKey::default(),
        }
    }
}

struct Arp {
    index: usize,
    timer: f32,
    playing: Option<u8>,
    gate_left: f32,
    going_down: bool,
}

pub struct Engine {
    sr: f32,
    pub params: Params,
    pub global: Global,
    voices: Vec<Voice>,
    next_voice: usize,
    age: u64,
    keys_down: Vec<u8>,
    latched: Vec<u8>,
    hold: bool,
    arp: Arp,
    arp_was_on: bool,
    lfo_phase: f32,
    lfo_amp: f32,
    lfo_trig: bool,
    bend: f32,
    modwheel: f32,
    hpf_state: f32,
    /// VCA TONE shelves (low-pass and high-pass states)
    tone_lp: f32,
    tone_hp: f32,
    chorus: Chorus,
    /// the delay section's own chorus
    slot_chorus: Chorus,
    fx: Fx,
    /// keys held in solo / unison, the last one sounds
    mono_stack: Vec<u8>,
    assign_was: u8,
    /// velocity of the last key (the arpeggio replays it)
    velocity: f32,

    noise: Rng,
    transpose: i32,
    learn_transpose: bool,
    /// measurement mode: feed a sine (Hz, phase) into the effects instead of the voices
    pub test_tone: Option<(f32, f32)>,
    /// measurement hooks: oscillator level into the filter, and the filter drive in volts
    pub osc_gain: f32,
    pub vcf_in: f32,
}

impl Engine {
    pub fn new(sr: f32) -> Self {
        Engine {
            sr,
            params: Params::default(),
            global: Global::default(),
            voices: (0..VOICES as u32).map(Voice::new).collect(),
            next_voice: 0,
            age: 0,
            keys_down: Vec::new(),
            latched: Vec::new(),
            hold: false,
            arp: Arp { index: 0, timer: 0.0, playing: None, gate_left: 0.0, going_down: false },
            arp_was_on: false,
            lfo_phase: 0.0,
            lfo_amp: 0.0,
            lfo_trig: false,
            bend: 0.0,
            modwheel: 0.0,
            hpf_state: 0.0,
            tone_lp: 0.0,
            tone_hp: 0.0,
            chorus: Chorus::new(sr),
            slot_chorus: Chorus::new(sr),
            fx: Fx::new(sr),
            mono_stack: Vec::new(),
            assign_was: 0,
            velocity: 1.0,
            noise: Rng(22222),
            transpose: 0,
            learn_transpose: false,
            test_tone: None,
            osc_gain: 1.0,
            vcf_in: VCF_IN,
        }
    }

    /// Notes currently gated (for lighting the keyboard).
    pub fn sounding(&self) -> [Option<u8>; VOICES] {
        let mut out = [None; VOICES];
        for (i, v) in self.voices.iter().enumerate() {
            if v.gate {
                out[i] = Some(v.note);
            }
        }
        out
    }

    pub fn transpose(&self) -> (i32, bool) {
        (self.transpose, self.learn_transpose)
    }

    fn any_gated(&self) -> bool {
        self.voices.iter().any(|v| v.gate)
    }

    /// Solo and unison: play `note` on the one voice (or on all of them).
    fn mono_play(&mut self, note: u8, retrigger: bool) {
        self.age += 1;
        let age = self.age;
        let unison = self.params.assign == 2;
        let vel = self.velocity;
        for (i, v) in self.voices.iter_mut().enumerate() {
            if i > 0 && !unison {
                v.off();
                continue;
            }
            v.detune = if unison { UNISON_SPREAD[i] } else { 0.0 };
            if retrigger || !v.gate {
                v.on(note, age, vel);
            } else {
                v.note = note;
            }
        }
    }

    fn voice_on(&mut self, note: u8) {
        let vel = self.velocity;
        if self.params.assign != 0 {
            let held = !self.mono_stack.is_empty();
            self.mono_stack.retain(|&x| x != note);
            self.mono_stack.push(note);
            // legato: no new attack while another key is still down
            self.mono_play(note, !(self.params.legato && held));
            return;
        }
        self.age += 1;
        let age = self.age;
        // same note already in a voice: reuse it
        if let Some(v) = self.voices.iter_mut().find(|v| v.note == note && v.busy()) {
            v.on(note, age, vel);
            return;
        }
        // next free voice in rotation, else the oldest one
        let mut chosen = None;
        for k in 0..VOICES {
            let i = (self.next_voice + k) % VOICES;
            if !self.voices[i].gate {
                chosen = Some(i);
                break;
            }
        }
        let i = chosen.unwrap_or_else(|| {
            (0..VOICES).min_by_key(|&i| self.voices[i].age).unwrap_or(0)
        });
        self.next_voice = (i + 1) % VOICES;
        self.voices[i].on(note, age, vel);
    }

    fn voice_off(&mut self, note: u8) {
        if self.params.assign != 0 {
            let was_top = self.mono_stack.last() == Some(&note);
            self.mono_stack.retain(|&x| x != note);
            if was_top {
                if let Some(&back) = self.mono_stack.last() {
                    self.mono_play(back, !self.params.legato);
                } else {
                    for v in self.voices.iter_mut() {
                        v.off();
                    }
                }
            }
            return;
        }
        for v in self.voices.iter_mut() {
            if v.note == note && v.gate {
                v.off();
            }
        }
    }

    fn all_voices_off(&mut self) {
        for v in self.voices.iter_mut() {
            v.off();
        }
        self.mono_stack.clear();
        self.arp.playing = None;
    }

    pub fn handle(&mut self, ev: Event) {
        let arp = self.params.arp_on;
        match ev {
            Event::NoteOn(n, _) if self.learn_transpose => {
                self.transpose = (n as i32 - 60).clamp(-12, 12);
                self.learn_transpose = false;
            }
            Event::KeyTranspose(on) => {
                self.learn_transpose = on;
                if !on {
                    self.transpose = 0;
                }
            }
            Event::NoteOn(n, vel) => {
                self.velocity = vel.clamp(1, 127) as f32 / 127.0;
                if self.keys_down.is_empty() && self.latched.is_empty() && !self.any_gated() {
                    // new phrase: the LFO delay starts again
                    self.lfo_amp = 0.0;
                    if self.params.lfo_key_trig {
                        // measured: the LFO then starts from its lowest point
                        self.lfo_phase = 0.0;
                    }
                }
                if arp && self.hold && self.keys_down.is_empty() {
                    // new chord replaces the latched one
                    self.latched.clear();
                }
                self.latched.retain(|&x| x != n);
                if !self.keys_down.contains(&n) {
                    self.keys_down.push(n);
                }
                if !arp {
                    self.voice_on(n);
                } else if self.arp.playing.is_none() {
                    self.arp.timer = 1.0; // start right away
                }
            }
            Event::NoteOff(n) => {
                self.keys_down.retain(|&x| x != n);
                if self.hold {
                    if !self.latched.contains(&n) {
                        self.latched.push(n);
                    }
                } else if !arp {
                    self.voice_off(n);
                }
            }
            Event::Hold(h) => {
                self.hold = h;
                if !h {
                    let gone: Vec<u8> =
                        self.latched.drain(..).filter(|n| !self.keys_down.contains(n)).collect();
                    if !arp {
                        for n in gone {
                            self.voice_off(n);
                        }
                    }
                }
            }
            Event::Bend(b) => self.bend = b.clamp(-1.0, 1.0),
            Event::ModWheel(m) => self.modwheel = m.clamp(0.0, 1.0),
            Event::LfoTrigger(t) => {
                if t && !self.lfo_trig {
                    self.lfo_amp = 0.0;
                }
                self.lfo_trig = t;
            }
            Event::AllNotesOff => {
                self.keys_down.clear();
                self.latched.clear();
                self.all_voices_off();
            }
        }
    }

    fn arp_notes(&self) -> Vec<u8> {
        let mut base: Vec<u8> = self.keys_down.iter().chain(self.latched.iter()).copied().collect();
        base.sort_unstable();
        base.dedup();
        let mut out = Vec::new();
        for oct in 0..=self.params.arp_range as u8 {
            for &n in &base {
                let x = n as u16 + oct as u16 * 12;
                if x < 128 {
                    out.push(x as u8);
                }
            }
        }
        out
    }

    fn arp_tick(&mut self, block_secs: f32) {
        let p = self.params;
        if p.assign != self.assign_was {
            // voice mode changed: start clean and give the held keys back
            self.assign_was = p.assign;
            self.all_voices_off();
            for v in self.voices.iter_mut() {
                v.detune = 0.0;
            }
            if !p.arp_on {
                let notes: Vec<u8> = self.keys_down.iter().chain(self.latched.iter()).copied().collect();
                for n in notes {
                    self.voice_on(n);
                }
            }
        }
        if p.arp_on != self.arp_was_on {
            self.arp_was_on = p.arp_on;
            self.all_voices_off();
            if !p.arp_on {
                // give the held keys back to the keyboard
                let notes: Vec<u8> = self.keys_down.iter().chain(self.latched.iter()).copied().collect();
                for n in notes {
                    self.voice_on(n);
                }
            }
            self.arp.index = 0;
            self.arp.timer = 1.0;
        }
        if !p.arp_on {
            return;
        }
        // 1.5 .. 50 Hz (service notes); 0.477 gives 8 steps a second, the reference synth's
        // 16th notes at its default 120 BPM (measured: 0.125 s per step)
        let rate_hz = if p.arp_sync {
            // steps per beat: 1/4, 1/8, 1/8 triplets, 1/16, 1/16 triplets, 1/32 (0.477 = 1/16)
            const DIV: [f32; 6] = [1.0, 2.0, 3.0, 4.0, 6.0, 8.0];
            let i = ((p.arp_rate * 6.0 + 0.2) as usize).min(5);
            self.global.tempo / 60.0 * DIV[i]
        } else {
            1.5 * (33.333f32).powf(p.arp_rate)
        };
        if self.arp.playing.is_some() {
            self.arp.gate_left -= block_secs;
            if self.arp.gate_left <= 0.0 {
                if let Some(n) = self.arp.playing.take() {
                    self.voice_off(n);
                }
            }
        }
        let notes = self.arp_notes();
        if notes.is_empty() {
            if let Some(n) = self.arp.playing.take() {
                self.voice_off(n);
            }
            self.arp.index = 0;
            self.arp.going_down = false;
            self.arp.timer = 1.0;
            return;
        }
        self.arp.timer += block_secs * rate_hz;
        if self.arp.timer >= 1.0 {
            self.arp.timer = self.arp.timer.fract().min(0.99);
            if let Some(n) = self.arp.playing.take() {
                self.voice_off(n);
            }
            let len = notes.len();
            let note = match p.arp_mode {
                0 => {
                    let n = notes[self.arp.index % len];
                    self.arp.index = (self.arp.index + 1) % len;
                    n
                }
                2 => {
                    let i = self.arp.index % len;
                    self.arp.index = (self.arp.index + 1) % len;
                    notes[len - 1 - i]
                }
                _ => {
                    // up & down, the top and bottom notes are not repeated
                    if len == 1 {
                        notes[0]
                    } else {
                        let cycle = 2 * len - 2;
                        let i = self.arp.index % cycle;
                        self.arp.index = (self.arp.index + 1) % cycle;
                        if i < len { notes[i] } else { notes[cycle - i] }
                    }
                }
            };
            self.voice_on(note);
            self.arp.playing = Some(note);
            // the reference synth holds each step almost to the next one and restarts the
            // envelope on every step (measured: no gap even with release at 0)
            self.arp.gate_left = 0.97 / rate_hz;
        }
    }

    /// Render interleaved stereo frames.
    pub fn render(&mut self, out: &mut [f32]) {
        let frames = out.len() / 2;
        let sr = self.sr;
        let p = self.params;
        let gl = self.global;
        self.arp_tick(frames as f32 / sr);

        // attack aims at 1.25 and stops at 1.0: 90 % is reached after 1.273 time constants
        let a_tau = lut_log(p.env_a, &ATTACK_T90) / 1.273;
        // -20 dB is 2.303 time constants
        let d_tau = lut_log(p.env_d, &FALL_T20) / 2.303;
        let r_tau = lut_log(p.env_r, &FALL_T20) / 2.303;
        let ec = EnvCoefs {
            a: 1.0 - (-1.0 / (a_tau * sr)).exp(),
            d: 1.0 - (-1.0 / (d_tau * sr)).exp(),
            s: p.env_s,
            r: 1.0 - (-1.0 / (r_tau * sr)).exp(),
        };
        let a2_tau = lut_log(p.env2_a, &ATTACK_T90) / 1.273;
        let d2_tau = lut_log(p.env2_d, &FALL_T20) / 2.303;
        let r2_tau = lut_log(p.env2_r, &FALL_T20) / 2.303;
        let ec2 = EnvCoefs {
            a: 1.0 - (-1.0 / (a2_tau * sr)).exp(),
            d: 1.0 - (-1.0 / (d2_tau * sr)).exp(),
            s: p.env2_s,
            r: 1.0 - (-1.0 / (r2_tau * sr)).exp(),
        };
        let gate_c = 1.0 - (-1.0 / (0.002 * sr)).exp();
        let cond = p.condition;
        let dco_range_semi = (p.dco_range.min(5) as f32 - 3.0) * 12.0;

        // measured on the reference synth: 1 Hz at 25 %, 4 Hz at 50 %, ~15 Hz at 75 %
        let lfo_hz = 0.25 * 256f32.powf(p.lfo_rate);
        // delay: a wait, then a fade-in (measured: ~2.2 s wait + 1.5 s fade at 100 %)
        let delay_hold = 2.0 * p.lfo_delay.powi(4);
        let delay_ramp = 1.5 * p.lfo_delay.powf(1.6);
        let lfo_running = !p.lfo_manual || self.lfo_trig;

        let range_semi = match gl.octave { 0 => -12.0, 2 => 12.0, _ => 0.0 } + self.transpose as f32;
        let tune_semi = gl.tune - 0.5; // +-50 cents
        let bend_semi = self.bend * p.bend_dco * 12.0;
        let base_cut_oct = lut(p.vcf_freq, &CUTOFF_OCT);
        let env_sign = if p.vcf_env_neg { -1.0 } else { 1.0 };
        let k = lut(p.vcf_res, &RES_K);
        let first_stage = lut(p.vcf_res, &FIRST_STAGE);
        for v in self.voices.iter_mut() {
            v.filter.set_first_stage(first_stage);
        }
        // the passband drops as resonance rises (measured -3 dB at 25 %, -7.3 dB at 100 %)
        // (and the self-oscillation level stays near -23 dB like the reference)
        let so = ((p.vcf_res - 0.72) / 0.28).clamp(0.0, 1.0);
        let res_loss_db = -7.3 * p.vcf_res.powf(0.6) - 2.0 * so * so * (3.0 - 2.0 * so);
        let comp = (1.0 + k) * 10f32.powf(res_loss_db / 20.0);
        let vca_gain = if p.vca_level < 0.02 { 0.0 } else { 10f32.powf(lut(p.vca_level, &VCA_DB) / 20.0) } * 2.69;
        let pw_max = 0.46;
        let nyq = 0.43 * sr;
        let saw_on = if p.saw { wave_gain(p.saw_lvl) } else { 0.0 };
        let pulse_on = if p.pulse { wave_gain(p.pulse_lvl) } else { 0.0 };
        // the sub and noise knobs follow the same measured curve
        let sub_g = wave_gain(p.sub);
        // unison: the reference's sub gains less than the other waves from the six voices
        // (fitted on two unison basses compared with the originals)
        let uni_w = if p.assign == 2 { [1.0, 1.0, 0.6] } else { [1.0, 1.0, 1.0] };
        let noise_g = wave_gain(p.noise);
        let glide_tau = lut(p.glide, &GLIDE_TAU);
        let glide_c = if p.assign == 0 || glide_tau < 1e-3 { 1.0 } else { 1.0 - (-1.0 / (glide_tau * sr)).exp() };
        let kybd = if p.kybd_neg { -p.vcf_kybd } else { p.vcf_kybd };
        let fxc = self.fx.coefs(&p, gl.tempo);
        let vib_sign = if p.dco_lfo_neg { -1.0 } else { 1.0 };
        let vcf_lfo_sign = if p.vcf_lfo_neg { -1.0 } else { 1.0 };
        let vca_rel = (vca_gain / 2.69).max(1e-4);
        // vibrato in semitones: measured +-0.32 at 25 %, +-1.0 at 50 %, +-8.3 at 100 %
        let vib_depth = if p.dco_lfo < 0.25 {
            lut(p.dco_lfo, &VIB_ST)
        } else {
            lut_log(p.dco_lfo, &VIB_ST[1..])
        };

        // global filter coefficients
        // measured: 0 = flat, then one-pole cuts at about 270, 530 and 1060 Hz
        let hp_fc = if p.hpf_gentle {
            // the second type: flat at 1, a light cut at 2, close to the first type at 3 (measured)
            match p.hpf { 2 => 83.0, 3 => 800.0, _ => 0.0 }
        } else {
            match p.hpf { 1 => 270.0, 2 => 530.0, 3 => 1060.0, _ => 0.0 }
        };
        // VCA TONE: below the middle a bass shelf (+12 dB at 0, corner 250 Hz), above it a
        // treble shelf (x3 at 100 %, corner 3 kHz), as measured on the reference
        let (tone_lo, tone_hi) = if p.vca_tone < 0.5 {
            (10f32.powf(12.0 * (1.0 - 2.0 * p.vca_tone).powf(0.66) / 20.0) - 1.0, 0.0)
        } else {
            (0.0, 2.0 * (2.0 * p.vca_tone - 1.0))
        };
        let tone_lp_a = (-2.0 * PI * 250.0 / sr).exp();
        let tone_hp_a = (-2.0 * PI * 3000.0 / sr).exp();
        // key velocity: 64 is neutral (measured: +-4.1 octaves of cutoff at full sensitivity)
        let vcf_vel = gl.vcf_vel * 4.1;
        let vca_vel = gl.vca_vel;
        let hp_a = (-2.0 * PI * hp_fc / sr).exp();

        let chc = ChorusCoefs::new(p.chorus, p.chorus_depth, p.chorus_mix, p.chorus_noise, sr);
        // the delay section's own chorus modes: CHORUS I (half wet), CHORUS II (all wet, wide)
        let slot_chc = match p.dly_mode {
            2 => Some(ChorusCoefs::new(1, 1.0, 0.5, p.chorus_noise, sr)),
            5 => Some(ChorusCoefs::new(1, 1.0, 0.35, p.chorus_noise, sr)),
            3 => Some(ChorusCoefs::new(2, 1.0, 1.0, p.chorus_noise, sr)),
            _ => None,
        };
        let kcv_c = 1.0 - (-1.0 / (0.002 * sr)).exp();
        let vcf_in = self.vcf_in;
        let osc_gain = self.osc_gain;

        let modw = self.modwheel;
        for f in 0..frames {
            // LFO (triangle)
            self.lfo_phase += lfo_hz / sr;
            if self.lfo_phase >= 1.0 {
                self.lfo_phase -= 1.0;
            }
            let tri = 1.0 - 4.0 * (self.lfo_phase - 0.5).abs();
            // self.lfo_amp holds the seconds since the LFO delay was restarted
            let amp = if lfo_running {
                self.lfo_amp += 1.0 / sr;
                let t = self.lfo_amp - delay_hold;
                if t <= 0.0 { 0.0 } else if delay_ramp < 0.005 { 1.0 } else { (t / delay_ramp).min(1.0) }
            } else {
                self.lfo_amp = 0.0;
                0.0
            };
            let lfo = tri * amp.max(modw);

            let mut mix = 0.0;
            for v in self.voices.iter_mut() {
                let gate_target = if v.gate { 1.0 } else { 0.0 };
                v.gate_amp += (gate_target - v.gate_amp) * gate_c;
                if !v.busy() {
                    continue;
                }
                // part tolerances: every voice's envelope runs a little faster or slower
                let speed = 1.0 + v.tol[2] * cond * 0.12;
                let scaled = |c: &EnvCoefs| EnvCoefs { a: c.a * speed, d: c.d * speed, s: c.s, r: c.r * speed };
                let env = v.env.step(&scaled(&ec));
                let env2 = v.env2.step(&scaled(&ec2));
                // slow analog-like drift
                if f == 0 {
                    if v.rng.next() > 0.97 {
                        v.drift_target = v.rng.next() * 0.04;
                    }
                }
                v.drift += (v.drift_target - v.drift) * 0.00002;

                if v.pitch < 0.0 || glide_c >= 1.0 {
                    v.pitch = v.note as f32;
                } else {
                    v.pitch += (v.note as f32 - v.pitch) * glide_c;
                }
                let semi = v.pitch + v.detune - 69.0 + range_semi + dco_range_semi + tune_semi + bend_semi
                    + lfo * vib_sign * vib_depth + v.drift + v.tol[0] * cond * 0.06;
                let freq = 440.0 * (semi / 12.0).exp2();
                let dt = (freq / sr).min(0.45);
                if v.kcv <= 0.0 {
                    v.kcv = freq;
                }
                v.kcv += (freq - v.kcv) * kcv_c;
                // the saw is an integrator (C7 1 nF charged through R36 200k by the KCV),
                // reset by TR5 at the end of each period: its height is KCV / pitch
                let height = (v.kcv / freq).clamp(0.5, 2.0);
                v.phase += dt;
                if v.phase >= 1.0 {
                    v.phase -= 1.0;
                    v.sub_state = -v.sub_state;
                }
                let t = v.phase;
                let saw = -1.0 + height * (2.0 * t - polyblep(t, dt));
                let pwm_src = match p.pwm_mode {
                    0 => 0.5 + 0.5 * lfo,
                    2 => env,
                    3 => 1.0 - env,
                    4 => env2,
                    5 => 1.0 - env2,
                    _ => 1.0,
                };
                let duty = 0.5 - pw_max * p.dco_pwm * pwm_src;
                // the pulse comes from a comparator on the saw: high while the ramp is above the
                // width voltage, so it falls together with the saw's reset (in phase with it)
                let rise = 1.0 - duty;
                let mut pulse = if t < rise { -1.0 } else { 1.0 };
                pulse -= polyblep(t, dt);
                let mut t2 = t - rise;
                if t2 < 0.0 {
                    t2 += 1.0;
                }
                pulse += polyblep(t2, dt);
                let dir = if t < dt { v.sub_state } else { -v.sub_state };
                let sub = if p.sub_on { v.sub_state + dir * polyblep(t, dt) } else { 0.0 };
                let nz = v.rng.next();
                // mix levels matched to the reference synth (square and sub +3.3 dB over saw, noise -3.4 dB)
                let osc = uni_w[0] * saw_on * saw + uni_w[1] * pulse_on * 0.87 * pulse + uni_w[2] * sub_g * 0.87 * sub
                    + noise_g * 0.86 * nz;

                // key follow: 100 % = one octave per octave, pivot at C4 (measured on the reference synth)
                let kb = (v.pitch + range_semi - 60.0) / 12.0 * kybd;
                let cut_oct = base_cut_oct
                    + env_sign * env * p.vcf_env * 9.0
                    + lfo * vcf_lfo_sign * p.vcf_lfo * 3.5
                    + kb
                    + self.bend * p.bend_vcf * 4.0
                    + vcf_vel * (v.vel * 127.0 - 64.0) / 63.0
                    + v.tol[1] * cond * 0.2;
                let fc = cut_oct.exp2().clamp(8.0, nyq);
                let g = (PI * fc / sr).tan();
                // a whisper of noise lets the filter start oscillating by itself, like the analog circuit
                // driven harder and turned down after: keeps resonance and self-oscillation as tame as the reference
                // past the oscillation point the analog filter is already singing when the
                // note starts (the VCA only opens it up), so give a resting filter a push
                if v.fresh {
                    v.fresh = false;
                    let rest = v.filter.s.iter().map(|x| x.abs()).sum::<f32>() < 0.02 * vcf_in;
                    if p.vcf_res > 0.72 && rest {
                        v.filter.s = [0.25 * vcf_in, 0.18 * vcf_in, 0.1 * vcf_in, 0.05 * vcf_in];
                    }
                }
                // low notes build up slowly, so they get a bigger nudge
                let kick = nz * (1e-5 + 1e-3 * p.vcf_res.powi(4) * (500.0 / fc).clamp(1.0, 20.0));
                // waveform mix -> volts at the IR3109 input, then the BA662 VCA's input pair
                let yv = v.filter.process((osc * osc_gain * 1.1 + kick) * vcf_in, g, k);
                let y = ba662_vca(yv, 1.0) / vcf_in * comp * 0.5 * VCF_TRIM;

                let amp = if p.vca_gate { v.gate_amp } else if p.vca_env2 { env2 } else { env };
                let vel_amp = if vca_vel > 0.0 { 1.0 - vca_vel + vca_vel * vel_gain(v.vel) } else { 1.0 };
                mix += y * amp * vca_gain * vel_amp * (1.0 + v.tol[3] * cond * 0.08);
            }
            // unison measured 8.5 dB over one voice; six detuned voices alone give about 7
            mix *= if p.assign == 2 { 0.32 * 1.19 } else { 0.32 };
            if let Some((hz, ph)) = self.test_tone.as_mut() {
                // measurement mode: a pure tone instead of the voices
                *ph = (*ph + *hz / sr).fract();
                mix = 0.25 * (2.0 * PI * *ph).sin();
            }

            if tone_lo != 0.0 || tone_hi != 0.0 {
                self.tone_lp = tone_lp_a * self.tone_lp + (1.0 - tone_lp_a) * mix;
                self.tone_hp = tone_hp_a * self.tone_hp + (1.0 - tone_hp_a) * mix;
                mix += tone_lo * self.tone_lp + tone_hi * (mix - self.tone_hp);
            }
            // global high-pass section
            let mono = match p.hpf {
                _ if hp_fc <= 0.0 => mix,
                _ => {
                    self.hpf_state = hp_a * self.hpf_state + (1.0 - hp_a) * mix;
                    mix - self.hpf_state
                }
            };

            // chorus, or the drive stage in its place
            let (l, r) = if fxc.drive != 0 {
                // the drive sits before the level control (measured: same gain at any VCA level)
                let y = self.fx.drive(mono / vca_rel, &fxc) * vca_rel;
                (y, y)
            } else if p.chorus == 0 {
                (mono, mono)
            } else {
                let h = [self.noise.next(), self.noise.next()];
                self.chorus.process(mono, &chc, h)
            };
            // delay section: echo, flanger and/or its own chorus
            let (l, r) = self.fx.echo(l, r, &fxc);
            let (l, r) = if let Some(cc) = &slot_chc {
                let h = [self.noise.next(), self.noise.next()];
                self.slot_chorus.process(0.5 * (l + r), cc, h)
            } else {
                (l, r)
            };
            let (l, r) = self.fx.flanger(l, r, &fxc);
            let (l, r) = self.fx.reverb(l, r, &fxc);
            let vol = gl.volume * gl.volume * 1.6;
            out[2 * f] = knee(l * vol);
            out[2 * f + 1] = knee(r * vol);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presets;

    fn render_secs(e: &mut Engine, secs: f32) -> (f32, bool) {
        let mut buf = vec![0.0f32; 256];
        let mut peak = 0.0f32;
        let mut bad = false;
        for _ in 0..((secs * 48000.0) as usize / 128) {
            e.render(&mut buf);
            for x in &buf {
                if !x.is_finite() {
                    bad = true;
                }
                peak = peak.max(x.abs());
            }
        }
        (peak, bad)
    }

    #[test]
    fn every_factory_patch_makes_clean_sound() {
        for p in presets::factory().iter() {
            let mut e = Engine::new(48000.0);
            e.params = p.params;
            for n in [48u8, 55, 60, 64] {
                e.handle(Event::NoteOn(n, 127));
            }
            let (peak, bad) = render_secs(&mut e, 1.5);
            assert!(!bad, "{} produced NaN", p.name);
            assert!(peak > 0.02, "{} is silent ({peak})", p.name);
            assert!(peak <= 1.0, "{} clips ({peak})", p.name);
            for n in [48u8, 55, 60, 64] {
                e.handle(Event::NoteOff(n));
            }
            let (_, bad) = render_secs(&mut e, 0.5);
            assert!(!bad);
            println!("{:<18} peak {:.3}", p.name, peak);
        }
    }

    /// Every sound of the library: no NaN, no clipping, and something comes out.
    #[test]
    fn library_plays_cleanly() {
        let lib = presets::library();
        let mut quiet = 0;
        for x in &lib {
            let mut e = Engine::new(48000.0);
            e.params = x.patch.params;
            for n in [48u8, 60, 64] {
                e.handle(Event::NoteOn(n, 127));
            }
            let (peak, bad) = render_secs(&mut e, 0.8);
            assert!(!bad, "{} produced NaN", x.patch.name);
            assert!(peak <= 1.0, "{} clips", x.patch.name);
            if peak < 0.01 {
                quiet += 1;
                println!("quiet in the first 0.8 s: {} ({peak:.4})", x.patch.name);
            }
        }
        assert!(quiet * 20 < lib.len(), "{quiet} quiet sounds");
        println!("{} library sounds, {quiet} quiet at first", lib.len());
    }

    #[test]
    fn solo_plays_the_last_key_and_goes_back() {
        let mut e = Engine::new(48000.0);
        e.params.assign = 1;
        let mut buf = vec![0.0f32; 256];
        e.render(&mut buf);
        e.handle(Event::NoteOn(60, 127));
        e.handle(Event::NoteOn(64, 127));
        let s = e.sounding();
        assert_eq!(s.iter().flatten().count(), 1);
        assert!(s.contains(&Some(64)));
        e.handle(Event::NoteOff(64));
        assert!(e.sounding().contains(&Some(60)));
        e.handle(Event::NoteOff(60));
        assert!(e.sounding().iter().all(|v| v.is_none()));
    }

    #[test]
    fn unison_uses_every_voice() {
        let mut e = Engine::new(48000.0);
        e.params.assign = 2;
        let mut buf = vec![0.0f32; 256];
        e.render(&mut buf);
        e.handle(Event::NoteOn(57, 127));
        assert_eq!(e.sounding().iter().filter(|v| **v == Some(57)).count(), VOICES);
    }

    #[test]
    fn arpeggiator_steps_through_notes() {
        let mut e = Engine::new(48000.0);
        e.params.arp_on = true;
        e.params.arp_rate = 0.5;
        e.handle(Event::NoteOn(60, 127));
        e.handle(Event::NoteOn(64, 127));
        e.handle(Event::NoteOn(67, 127));
        let mut seen = std::collections::BTreeSet::new();
        let mut buf = vec![0.0f32; 256];
        for _ in 0..800 {
            e.render(&mut buf);
            for n in e.sounding().iter().flatten() {
                seen.insert(*n);
            }
        }
        assert!(seen.contains(&60) && seen.contains(&64) && seen.contains(&67), "{seen:?}");
    }

    #[test]
    fn hold_keeps_notes_and_release_stops_them() {
        let mut e = Engine::new(48000.0);
        e.handle(Event::Hold(true));
        e.handle(Event::NoteOn(60, 127));
        e.handle(Event::NoteOff(60));
        assert!(e.sounding().iter().any(|v| *v == Some(60)));
        e.handle(Event::Hold(false));
        assert!(e.sounding().iter().all(|v| v.is_none()));
    }

    #[test]
    fn six_voices_steal_oldest() {
        let mut e = Engine::new(48000.0);
        for n in 60..67u8 {
            e.handle(Event::NoteOn(n, 127));
        }
        let s = e.sounding();
        assert!(!s.contains(&Some(60)) && s.contains(&Some(66)), "{s:?}");
    }
}
