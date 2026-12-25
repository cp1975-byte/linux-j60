# Linux-J60

A native Linux 6-voice polyphonic synthesizer modelled on the classic early-80s analog poly sound:
one oscillator per voice with saw, pulse and sub, a resonant 4-pole filter, a high-pass filter, an
envelope, an LFO, an arpeggiator and the famous stereo chorus. It also has extras like solo and unison
modes, glide, drive, echo, flanger and reverb.

![Linux-J60](shots/main.png)

## Features

- Circuit-level models of the oscillator, the 4-pole filter, the VCA and the chorus.
  - The filter self-oscillates, and its resonance shapes the sound the way the hardware does.
- 632 factory sounds, sorted by type (bass, brass, keys, leads, pads, strings and more), plus a
  56-slot memory bank.
- Velocity to the filter and the level, VCA tone, a second high-pass type, and LFO key trigger.
- Effects: drive (overdrive and distortion), echo (with tempo sync), chorus I / II / I+II, flanger
  and reverb.
- MIDI keyboard input and MIDI clock (tempo) through ALSA. You can also play with the mouse or the
  computer keyboard (A W S E D F T G Y H U J K, with Z / X to change octave).
- An offline renderer for making WAV files from the command line.

## Build and run

You need [Rust](https://rustup.rs) and the ALSA library (`libasound2`, installed on almost every
Linux desktop).

```sh
cargo build --release
./target/release/linux-j60
```

### Command-line extras

```sh
# take a screenshot of the window
./target/release/linux-j60 --screenshot shot.png

# render notes to a WAV file (note:start:end[:velocity], times in seconds)
./target/release/linux-j60 --render-wav out.wav --len 2 --notes "60:0:1:100;64:0:1:100;67:0:1:100"
```

## Status

The standalone synth is working. A plugin version (for use inside a DAW) is planned.
