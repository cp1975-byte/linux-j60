//! Linux-J60: a six-voice analog-style polyphonic synthesizer for Linux.

mod circuit;
mod dsp;
mod factory_data;
mod fx;
mod linux_io;
mod offline;
mod params;
mod presets;
mod ui;

use eframe::egui;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

fn main() -> eframe::Result<()> {
    let mut screenshot: Option<PathBuf> = None;
    let all: Vec<String> = std::env::args().skip(1).collect();
    if all.iter().any(|a| a == "--render-wav") {
        if let Err(e) = offline::run(&all) {
            eprintln!("render failed: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let mut args = all.into_iter();
    while let Some(a) = args.next() {
        if a == "--audio-check" {
            linux_io::check();
            return Ok(());
        }
        if a == "--screenshot" {
            screenshot = args.next().map(PathBuf::from);
        } else if let Some(p) = a.strip_prefix("--screenshot=") {
            screenshot = Some(PathBuf::from(p));
        }
    }

    let shared = Arc::new(Mutex::new(linux_io::Shared::new()));
    if screenshot.is_none() {
        linux_io::start_audio(shared.clone());
        linux_io::start_midi(shared.clone());
    } else {
        let mut s = shared.lock().unwrap();
        s.audio_status = "Audio on · 48 kHz".into();
        s.audio_ok = true;
        s.midi_status = "No MIDI keyboard connected".into();
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Linux-J60 — polyphonic synthesizer")
        .with_app_id("linux-j60")
        .with_inner_size([1440.0, 630.0])
        .with_min_inner_size([960.0, 420.0]);
    if screenshot.is_some() {
        viewport = viewport.with_active(false);
        #[cfg(target_os = "windows")]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions { viewport, ..Default::default() };
    #[cfg(target_os = "macos")]
    if screenshot.is_some() {
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        options.event_loop_builder = Some(Box::new(|b| {
            b.with_activate_ignoring_other_apps(false);
        }));
    }
    let shot = screenshot.clone();
    eframe::run_native(
        "Linux-J60",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(ui::SynthApp::new(shared, shot)))
        }),
    )
}
