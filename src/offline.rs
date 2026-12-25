//! `--render-wav`: play a list of notes through the engine without a sound card
//! and write a WAV file. Used to compare this synth against other instruments.
//!
//! linux-j60 --render-wav out.wav --len 3 --notes "60:0.2:2.0;64:0.2:2.0:90" --params "vcf_freq=0.5;env_a=0.2" [--volume 0.7]

use crate::dsp::{Engine, Event};
use crate::params::{Global, Params};

pub fn run(args: &[String]) -> Result<(), String> {
    let mut out = None;
    let mut len = 3.0f32;
    let mut notes = String::new();
    let mut params = String::new();
    let mut global = Global::default();
    let mut tone = None;
    let mut osc_gain = 1.0f32;
    let mut i = 0;
    while i < args.len() {
        let next = args.get(i + 1).cloned().unwrap_or_default();
        match args[i].as_str() {
            "--render-wav" => out = Some(next),
            "--len" => len = next.parse().map_err(|_| "bad --len")?,
            "--notes" => notes = next,
            "--params" => params = next,
            "--volume" => global.volume = next.parse().map_err(|_| "bad --volume")?,
            "--tone" => tone = Some(next.parse::<f32>().map_err(|_| "bad --tone")?),
            "--tempo" => global.tempo = next.parse().map_err(|_| "bad --tempo")?,
            "--vcf-vel" => global.vcf_vel = next.parse().map_err(|_| "bad --vcf-vel")?,
            "--vca-vel" => global.vca_vel = next.parse().map_err(|_| "bad --vca-vel")?,
            "--osc-gain" => osc_gain = next.parse().map_err(|_| "bad --osc-gain")?,
            _ => {
                i += 1;
                continue;
            }
        }
        i += 2;
    }
    let out = out.ok_or("missing output file")?;
    let sr = 48_000u32;
    let mut engine = Engine::new(sr as f32);
    engine.params = Params::from_text(&params);
    engine.global = global;
    engine.osc_gain = osc_gain;
    engine.test_tone = tone.map(|hz| (hz, 0.0));

    // (time, event)
    let mut events: Vec<(f32, Event)> = Vec::new();
    for n in notes.split(';').filter(|s| !s.trim().is_empty()) {
        let parts: Vec<&str> = n.split(':').collect();
        if parts.len() != 3 && parts.len() != 4 {
            return Err(format!("bad note '{n}', expected pitch:start:end[:velocity]"));
        }
        let vel: u8 = parts.get(3).map(|v| v.trim().parse().unwrap_or(127)).unwrap_or(127);
        let p: u8 = parts[0].trim().parse().map_err(|_| "bad pitch")?;
        let s: f32 = parts[1].trim().parse().map_err(|_| "bad start")?;
        let e: f32 = parts[2].trim().parse().map_err(|_| "bad end")?;
        events.push((s, Event::NoteOn(p, vel)));
        events.push((e, Event::NoteOff(p)));
    }
    events.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());

    let total = (len * sr as f32) as usize;
    let block = 32usize;
    let mut buf = vec![0.0f32; block * 2];
    let mut samples: Vec<f32> = Vec::with_capacity(total * 2);
    let mut next_ev = 0;
    let mut pos = 0usize;
    while pos < total {
        let t = pos as f32 / sr as f32;
        while next_ev < events.len() && events[next_ev].0 <= t {
            engine.handle(events[next_ev].1);
            next_ev += 1;
        }
        engine.render(&mut buf);
        samples.extend_from_slice(&buf);
        pos += block;
    }
    samples.truncate(total * 2);
    write_wav(&out, &samples, sr).map_err(|e| e.to_string())
}

fn write_wav(path: &str, samples: &[f32], sr: u32) -> std::io::Result<()> {
    let mut d = Vec::with_capacity(44 + samples.len() * 4);
    let data_len = (samples.len() * 4) as u32;
    d.extend_from_slice(b"RIFF");
    d.extend_from_slice(&(36 + data_len).to_le_bytes());
    d.extend_from_slice(b"WAVEfmt ");
    d.extend_from_slice(&16u32.to_le_bytes());
    d.extend_from_slice(&3u16.to_le_bytes()); // float
    d.extend_from_slice(&2u16.to_le_bytes());
    d.extend_from_slice(&sr.to_le_bytes());
    d.extend_from_slice(&(sr * 8).to_le_bytes());
    d.extend_from_slice(&8u16.to_le_bytes());
    d.extend_from_slice(&32u16.to_le_bytes());
    d.extend_from_slice(b"data");
    d.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        d.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(path, d)
}
