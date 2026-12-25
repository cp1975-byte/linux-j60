//! Sound output and MIDI input through the system's ALSA library
//! (libasound.so.2, which also routes to PipeWire / PulseAudio / JACK).
//! The library is loaded at run time, so building needs no extra packages.

use crate::dsp::{Engine, Event, VOICES};
use crate::params::{Global, Params};
use libloading::{Library, Symbol};
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CStr, CString};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const SAMPLE_RATE: u32 = 48_000;
const BLOCK: usize = 128;

/// What the panel and the sound/MIDI threads share.
pub struct Shared {
    pub params: Params,
    pub global: Global,
    pub events: Vec<Event>,
    pub sounding: [Option<u8>; VOICES],
    pub audio_status: String,
    pub audio_ok: bool,
    pub midi_status: String,
    pub midi_devices: Vec<String>,
    /// Controller changes and program changes coming from MIDI, for the panel to apply.
    pub midi_cc: Vec<(u8, u8)>,
    pub midi_program: Option<u8>,
    pub midi_activity: Option<Instant>,
    pub level: f32,
    /// key transposition in semitones, and whether the next key will set it
    pub transpose: (i32, bool),
    /// how many note messages arrived over MIDI (for the self-check)
    pub midi_notes: u32,
    /// tempo worked out from incoming MIDI clock (24 ticks a beat)
    pub midi_tempo: Option<f32>,
}

impl Shared {
    pub fn new() -> Self {
        Shared {
            params: Params::default(),
            global: Global::default(),
            events: Vec::new(),
            sounding: [None; VOICES],
            audio_status: "Starting audio…".into(),
            audio_ok: false,
            midi_status: "MIDI off".into(),
            midi_devices: Vec::new(),
            midi_cc: Vec::new(),
            midi_program: None,
            midi_activity: None,
            level: 0.0,
            transpose: (0, false),
            midi_notes: 0,
            midi_tempo: None,
        }
    }
}

pub type SharedRef = Arc<Mutex<Shared>>;

fn load_alsa() -> Result<Library, String> {
    for name in ["libasound.so.2", "libasound.so"] {
        if let Ok(lib) = unsafe { Library::new(name) } {
            return Ok(lib);
        }
    }
    Err("could not find the ALSA sound library (libasound)".into())
}

// ---------------------------------------------------------------- audio

type PcmOpen = unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int, c_int) -> c_int;
type PcmSetParams = unsafe extern "C" fn(*mut c_void, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int;
type PcmWritei = unsafe extern "C" fn(*mut c_void, *const c_void, c_ulong) -> c_long;
type PcmRecover = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;
type StrError = unsafe extern "C" fn(c_int) -> *const c_char;

fn err_text(lib: &Library, e: c_int) -> String {
    unsafe {
        if let Ok(f) = lib.get::<StrError>(b"snd_strerror\0") {
            let p = f(e);
            if !p.is_null() {
                return CStr::from_ptr(p).to_string_lossy().into_owned();
            }
        }
    }
    format!("error {e}")
}

pub fn start_audio(shared: SharedRef) {
    std::thread::Builder::new()
        .name("audio".into())
        .spawn(move || {
            if let Err(e) = audio_thread(&shared) {
                let mut s = shared.lock().unwrap();
                s.audio_status = format!("No audio: {e}");
                s.audio_ok = false;
            }
        })
        .ok();
}

fn audio_thread(shared: &SharedRef) -> Result<(), String> {
    let lib = load_alsa()?;
    unsafe {
        let open: Symbol<PcmOpen> = lib.get(b"snd_pcm_open\0").map_err(|e| e.to_string())?;
        let set_params: Symbol<PcmSetParams> = lib.get(b"snd_pcm_set_params\0").map_err(|e| e.to_string())?;
        let writei: Symbol<PcmWritei> = lib.get(b"snd_pcm_writei\0").map_err(|e| e.to_string())?;
        let recover: Symbol<PcmRecover> = lib.get(b"snd_pcm_recover\0").map_err(|e| e.to_string())?;

        let mut pcm: *mut c_void = std::ptr::null_mut();
        let dev = CString::new("default").unwrap();
        let r = open(&mut pcm, dev.as_ptr(), 0, 0);
        if r < 0 {
            return Err(format!("could not open the audio output ({})", err_text(&lib, r)));
        }
        // FLOAT_LE = 14, RW_INTERLEAVED = 3, 2 channels, ~12 ms latency
        let r = set_params(pcm, 14, 3, 2, SAMPLE_RATE, 1, 12_000);
        if r < 0 {
            return Err(format!("the audio output refused the format ({})", err_text(&lib, r)));
        }
        {
            let mut s = shared.lock().unwrap();
            s.audio_status = format!("Audio on · {} kHz", SAMPLE_RATE / 1000);
            s.audio_ok = true;
        }

        let mut engine = Engine::new(SAMPLE_RATE as f32);
        let mut buf = vec![0.0f32; BLOCK * 2];
        let mut events = Vec::new();
        loop {
            {
                let mut s = shared.lock().unwrap();
                engine.params = s.params;
                engine.global = s.global;
                std::mem::swap(&mut events, &mut s.events);
                s.sounding = engine.sounding();
                s.transpose = engine.transpose();
            }
            for ev in events.drain(..) {
                engine.handle(ev);
            }
            engine.render(&mut buf);
            let peak = buf.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            {
                let mut s = shared.lock().unwrap();
                s.level = s.level * 0.9 + peak * 0.1;
            }
            let mut off = 0usize;
            while off < BLOCK {
                let n = writei(pcm, buf[off * 2..].as_ptr() as *const c_void, (BLOCK - off) as c_ulong);
                if n < 0 {
                    let rr = recover(pcm, n as c_int, 1);
                    if rr < 0 {
                        return Err(format!("the audio output stopped ({})", err_text(&lib, rr)));
                    }
                } else {
                    off += n as usize;
                }
            }
        }
    }
}

// ---------------------------------------------------------------- midi

type SeqOpen = unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int, c_int) -> c_int;
type SeqSetName = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;
type SeqSimplePort = unsafe extern "C" fn(*mut c_void, *const c_char, c_uint, c_uint) -> c_int;
type SeqClientId = unsafe extern "C" fn(*mut c_void) -> c_int;
type SeqEventInput = unsafe extern "C" fn(*mut c_void, *mut *mut u8) -> c_int;
type SeqConnectFrom = unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int) -> c_int;
type InfoMalloc = unsafe extern "C" fn(*mut *mut c_void) -> c_int;
type InfoSetInt = unsafe extern "C" fn(*mut c_void, c_int);
type InfoGetInt = unsafe extern "C" fn(*const c_void) -> c_int;
type InfoGetUInt = unsafe extern "C" fn(*const c_void) -> c_uint;
type InfoGetName = unsafe extern "C" fn(*const c_void) -> *const c_char;
type QueryNext = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;

pub fn start_midi(shared: SharedRef) {
    std::thread::Builder::new()
        .name("midi".into())
        .spawn(move || {
            if let Err(e) = midi_thread(&shared) {
                shared.lock().unwrap().midi_status = format!("No MIDI: {e}");
            }
        })
        .ok();
}

macro_rules! sym {
    ($lib:expr, $t:ty, $name:literal) => {
        *$lib.get::<$t>(concat!($name, "\0").as_bytes()).map_err(|e| e.to_string())?
    };
}

fn midi_thread(shared: &SharedRef) -> Result<(), String> {
    let lib = load_alsa()?;
    unsafe {
        let open: SeqOpen = sym!(lib, SeqOpen, "snd_seq_open");
        let set_name: SeqSetName = sym!(lib, SeqSetName, "snd_seq_set_client_name");
        let simple_port: SeqSimplePort = sym!(lib, SeqSimplePort, "snd_seq_create_simple_port");
        let client_id: SeqClientId = sym!(lib, SeqClientId, "snd_seq_client_id");
        let event_input: SeqEventInput = sym!(lib, SeqEventInput, "snd_seq_event_input");
        let connect_from: SeqConnectFrom = sym!(lib, SeqConnectFrom, "snd_seq_connect_from");
        let ci_malloc: InfoMalloc = sym!(lib, InfoMalloc, "snd_seq_client_info_malloc");
        let ci_set_client: InfoSetInt = sym!(lib, InfoSetInt, "snd_seq_client_info_set_client");
        let ci_get_client: InfoGetInt = sym!(lib, InfoGetInt, "snd_seq_client_info_get_client");
        let ci_get_name: InfoGetName = sym!(lib, InfoGetName, "snd_seq_client_info_get_name");
        let next_client: QueryNext = sym!(lib, QueryNext, "snd_seq_query_next_client");
        let pi_malloc: InfoMalloc = sym!(lib, InfoMalloc, "snd_seq_port_info_malloc");
        let pi_set_client: InfoSetInt = sym!(lib, InfoSetInt, "snd_seq_port_info_set_client");
        let pi_set_port: InfoSetInt = sym!(lib, InfoSetInt, "snd_seq_port_info_set_port");
        let pi_get_port: InfoGetInt = sym!(lib, InfoGetInt, "snd_seq_port_info_get_port");
        let pi_get_caps: InfoGetUInt = sym!(lib, InfoGetUInt, "snd_seq_port_info_get_capability");
        let pi_get_name: InfoGetName = sym!(lib, InfoGetName, "snd_seq_port_info_get_name");
        let next_port: QueryNext = sym!(lib, QueryNext, "snd_seq_query_next_port");

        let mut seq: *mut c_void = std::ptr::null_mut();
        let dev = CString::new("default").unwrap();
        // SND_SEQ_OPEN_INPUT = 2, SND_SEQ_NONBLOCK = 1
        let r = open(&mut seq, dev.as_ptr(), 2, 1);
        if r < 0 {
            return Err("the ALSA MIDI system is not available".into());
        }
        let name = CString::new("Linux-J60").unwrap();
        set_name(seq, name.as_ptr());
        let pname = CString::new("Linux-J60 MIDI In").unwrap();
        // caps WRITE|SUBS_WRITE, type MIDI_GENERIC|APPLICATION
        let my_port = simple_port(seq, pname.as_ptr(), (1 << 1) | (1 << 6), (1 << 1) | (1 << 20));
        if my_port < 0 {
            return Err("could not create the MIDI input".into());
        }
        let me = client_id(seq);
        let mut cinfo: *mut c_void = std::ptr::null_mut();
        let mut pinfo: *mut c_void = std::ptr::null_mut();
        ci_malloc(&mut cinfo);
        pi_malloc(&mut pinfo);

        let mut connected: Vec<(c_int, c_int)> = Vec::new();
        let mut last_scan = Instant::now() - Duration::from_secs(10);
        // MIDI clock: (last tick, smoothed tick spacing in s, ticks counted)
        let mut clock: (Option<Instant>, f64, u64) = (None, 0.0, 0);
        shared.lock().unwrap().midi_status = "MIDI ready".into();

        loop {
            if last_scan.elapsed() > Duration::from_secs(2) {
                last_scan = Instant::now();
                let mut names = Vec::new();
                ci_set_client(cinfo, -1);
                while next_client(seq, cinfo) >= 0 {
                    let client = ci_get_client(cinfo);
                    if client == 0 || client == me {
                        continue;
                    }
                    let cname = CStr::from_ptr(ci_get_name(cinfo)).to_string_lossy().into_owned();
                    if cname.contains("Midi Through") {
                        continue;
                    }
                    pi_set_client(pinfo, client);
                    pi_set_port(pinfo, -1);
                    while next_port(seq, pinfo) >= 0 {
                        let caps = pi_get_caps(pinfo);
                        // READ | SUBS_READ, and not a port that only talks to its own app
                        if caps & 1 != 0 && caps & (1 << 5) != 0 && caps & (1 << 7) == 0 {
                            let port = pi_get_port(pinfo);
                            let pn = CStr::from_ptr(pi_get_name(pinfo)).to_string_lossy().into_owned();
                            names.push(pn);
                            if !connected.contains(&(client, port)) {
                                connect_from(seq, my_port, client, port);
                                connected.push((client, port));
                            }
                        }
                    }
                }
                let mut s = shared.lock().unwrap();
                s.midi_status = if names.is_empty() {
                    "No MIDI keyboard connected".into()
                } else {
                    format!("MIDI: {}", names.join(", "))
                };
                s.midi_devices = names;
            }

            let mut got_any = false;
            loop {
                let mut ev: *mut u8 = std::ptr::null_mut();
                let r = event_input(seq, &mut ev);
                if r < 0 || ev.is_null() {
                    break;
                }
                got_any = true;
                let ty = *ev;
                let data = ev.add(16);
                let mut s = shared.lock().unwrap();
                s.midi_activity = Some(Instant::now());
                match ty {
                    6 => {
                        let note = *data.add(1);
                        let vel = *data.add(2);
                        s.events.push(if vel == 0 { Event::NoteOff(note) } else { Event::NoteOn(note, vel) });
                        s.midi_notes += 1;
                    }
                    7 => {
                        let note = *data.add(1);
                        s.events.push(Event::NoteOff(note));
                    }
                    10 => {
                        let param = (data.add(4) as *const u32).read_unaligned();
                        let value = (data.add(8) as *const i32).read_unaligned();
                        let (param, value) = (param.min(127) as u8, value.clamp(0, 127) as u8);
                        match param {
                            1 => s.events.push(Event::ModWheel(value as f32 / 127.0)),
                            64 => s.events.push(Event::Hold(value >= 64)),
                            120 | 123 => s.events.push(Event::AllNotesOff),
                            _ => s.midi_cc.push((param, value)),
                        }
                    }
                    11 => {
                        let value = (data.add(8) as *const i32).read_unaligned();
                        s.midi_program = Some(value.clamp(0, 127) as u8);
                    }
                    13 => {
                        let value = (data.add(8) as *const i32).read_unaligned();
                        s.events.push(Event::Bend(value as f32 / 8192.0));
                    }
                    36 => {
                        // MIDI clock: average the tick spacing and report the tempo
                        let now = Instant::now();
                        if let Some(prev) = clock.0 {
                            let dt = now.duration_since(prev).as_secs_f64();
                            if dt > 0.0 && dt < 0.2 {
                                clock.1 = if clock.1 <= 0.0 { dt } else { clock.1 * 0.95 + dt * 0.05 };
                                clock.2 += 1;
                                if clock.2 % 24 == 0 {
                                    let bpm = (60.0 / (24.0 * clock.1)) as f32;
                                    s.midi_tempo = Some((bpm * 10.0).round() / 10.0);
                                }
                            } else {
                                clock.1 = 0.0;
                            }
                        }
                        clock.0 = Some(now);
                    }
                    _ => {}
                }
            }
            if !got_any {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

/// `--audio-check`: start sound and MIDI like the app does, but play silence
/// for a moment and report what happened (used to test the setup).
pub fn check() {
    let shared: SharedRef = Arc::new(Mutex::new(Shared::new()));
    shared.lock().unwrap().params.vca_level = 0.0;
    shared.lock().unwrap().global.volume = 0.0;
    start_audio(shared.clone());
    start_midi(shared.clone());
    let wait = std::env::var("LINUX_J60_CHECK_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
    std::thread::sleep(Duration::from_secs(wait));
    let s = shared.lock().unwrap();
    println!("midi notes received: {}", s.midi_notes);
    println!("audio: {} (ok = {})", s.audio_status, s.audio_ok);
    println!("midi:  {}", s.midi_status);
}
