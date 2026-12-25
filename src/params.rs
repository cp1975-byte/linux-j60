//! All panel settings of the synth, plus a tiny text format to save them.

pub trait Field: Sized + Copy {
    fn to_text(&self) -> String;
    fn from_text(s: &str) -> Option<Self>;
}
impl Field for f32 {
    fn to_text(&self) -> String {
        format!("{:.4}", self)
    }
    fn from_text(s: &str) -> Option<Self> {
        s.parse().ok().map(|v: f32| v.clamp(0.0, 1.0))
    }
}
impl Field for bool {
    fn to_text(&self) -> String {
        if *self { "1".into() } else { "0".into() }
    }
    fn from_text(s: &str) -> Option<Self> {
        Some(s.trim() == "1")
    }
}
impl Field for u8 {
    fn to_text(&self) -> String {
        self.to_string()
    }
    fn from_text(s: &str) -> Option<Self> {
        s.parse().ok()
    }
}

macro_rules! params {
    ($( $name:ident : $ty:ty = $def:expr ),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Params { $( pub $name: $ty ),* }
        impl Default for Params {
            fn default() -> Self { Params { $( $name: $def ),* } }
        }
        impl Params {
            pub fn to_text(&self) -> String {
                let mut out = Vec::new();
                $( out.push(format!("{}={}", stringify!($name), Field::to_text(&self.$name))); )*
                out.join(";")
            }
            pub fn from_text(text: &str) -> Params {
                let mut p = Params::default();
                for item in text.split(';') {
                    let mut kv = item.splitn(2, '=');
                    let (Some(k), Some(v)) = (kv.next(), kv.next()) else { continue };
                    match k.trim() {
                        $( stringify!($name) => { if let Some(x) = <$ty as Field>::from_text(v) { p.$name = x; } } )*
                        _ => {}
                    }
                }
                p.sanitize();
                p
            }
        }
    };
}

params! {
    // arpeggio
    arp_on: bool = false,
    arp_mode: u8 = 0,      // 0 up, 1 up&down, 2 down
    arp_range: u8 = 0,     // 0..2 -> 1..3 octaves
    arp_rate: f32 = 0.477,
    arp_sync: bool = false, // steps follow the tempo; RATE then picks the note length  // 8 steps/s, like the reference synth at 120 BPM
    // lfo
    lfo_rate: f32 = 0.45,
    lfo_delay: f32 = 0.0,
    lfo_manual: bool = false, // trigger mode: false = auto, true = manual
    lfo_key_trig: bool = false, // a new phrase restarts the LFO from its lowest point
    // dco
    dco_range: u8 = 3,     // 0..5 = 64' 32' 16' 8' 4' 2' (8' is the normal pitch)
    dco_lfo: f32 = 0.0,
    dco_lfo_neg: bool = false, // vibrato starts downwards
    dco_pwm: f32 = 0.0,
    pwm_mode: u8 = 1,      // 0 LFO, 1 manual, 2 ENV-1, 3 ENV-1 inverted, 4 ENV-2, 5 ENV-2 inverted
    pulse: bool = false,
    saw: bool = true,
    pulse_lvl: f32 = 1.0,  // level of the pulse wave when it is on
    saw_lvl: f32 = 1.0,    // level of the sawtooth when it is on
    sub_on: bool = false,
    sub: f32 = 0.0,
    noise: f32 = 0.0,
    // hpf
    hpf: u8 = 0,           // 0 flat, 1..3 cut more bass (as measured on the reference synth)
    hpf_gentle: bool = false, // the second HPF type: 1 = flat, 2 = light cut, 3 = strong
    // vcf
    vcf_freq: f32 = 0.75,
    vcf_res: f32 = 0.0,
    vcf_env_neg: bool = false,
    vcf_env: f32 = 0.2,
    vcf_lfo: f32 = 0.0,
    vcf_lfo_neg: bool = false, // the LFO closes the filter where it would open it
    vcf_kybd: f32 = 0.5,
    kybd_neg: bool = false, // key follow working the other way (higher notes darker)
    // vca
    vca_gate: bool = false,
    vca_level: f32 = 0.6,
    vca_tone: f32 = 0.5,   // below the middle: more bass and level; above: more treble
    vca_env2: bool = false, // when the VCA follows an envelope: false = ENV-1, true = ENV-2
    // envelope
    env_a: f32 = 0.0,
    env_d: f32 = 0.35,
    env_s: f32 = 0.7,
    env_r: f32 = 0.25,
    // a second envelope (only for the amplifier), as in the reference synth
    env2_a: f32 = 0.0,
    env2_d: f32 = 0.35,
    env2_s: f32 = 0.7,
    env2_r: f32 = 0.25,
    // chorus: 0 off, 1 = I, 2 = II (the service notes list only OFF, I, II)
    chorus: u8 = 1,        // 3 = I+II, an extra taken from the separate chorus plug-in
    chorus_noise: f32 = 0.25,
    chorus_mix: f32 = 0.5,
    chorus_depth: f32 = 1.0, // how wide the chorus sweeps (1 = the board's full sweep)
    // bender amounts
    bend_dco: f32 = 0.15,
    bend_vcf: f32 = 0.0,
    // how far each voice drifts from the others (aged analog parts)
    condition: f32 = 0.25,
    // voices: 0 poly, 1 solo (one voice, last note), 2 unison (all voices on one note)
    assign: u8 = 0,
    legato: bool = false,  // solo: no new attack while a key is still held
    glide: f32 = 0.0,      // portamento time (solo and unison)
    // effects after the chorus board
    drive: u8 = 0,         // 0 off, 1 overdrive, 2 distortion (replaces the chorus)
    drive_amt: f32 = 0.5,
    drive_tone: f32 = 0.5,
    dly_lvl: f32 = 0.0,
    dly_time: f32 = 0.5,
    dly_sync: bool = false, // time as a note length at 120 BPM
    // delay section: 0 echo, 1 echo bouncing right/left, 2 chorus I, 3 chorus II (wide),
    // 4 flanger, 5 echo + chorus
    dly_mode: u8 = 0,
    rev_lvl: f32 = 0.0,
    rev_type: u8 = 2,      // 0 ambience, 1 room, 2 hall 1, 3 hall 2, 4 plate, 5 modulated
    rev_time: f32 = 0.5,
}

impl Params {
    pub fn sanitize(&mut self) {
        self.arp_mode = self.arp_mode.min(2);
        self.arp_range = self.arp_range.min(2);
        self.pwm_mode = self.pwm_mode.min(5);
        self.assign = self.assign.min(2);
        self.drive = self.drive.min(2);
        self.dly_mode = self.dly_mode.min(5);
        self.rev_type = self.rev_type.min(5);
        self.dco_range = self.dco_range.min(5);
        self.hpf = self.hpf.min(3);
        self.chorus = self.chorus.min(3);
    }
}

/// Settings that belong to the instrument, not to a sound.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Global {
    pub volume: f32,
    pub tune: f32, // 0.5 = centre, +-50 cents
    /// bender-panel TRANSPOSE switch: 0 = L, 1 = M, 2 = H
    pub octave: u8,
    /// how much key velocity opens the filter / sets the loudness (0 = not at all)
    pub vcf_vel: f32,
    pub vca_vel: f32,
    /// BPM for the synced echo and arpeggio (follows MIDI clock when one arrives)
    pub tempo: f32,
}

impl Default for Global {
    fn default() -> Self {
        Global { volume: 0.45, tune: 0.5, octave: 1, vcf_vel: 0.41, vca_vel: 0.0, tempo: 120.0 }
    }
}
