//! The panel: a 1980s six-voice poly synth front panel drawn with egui,
//! with a software-style top bar and status bar.

use crate::dsp::{Event, VOICES};
use crate::linux_io::SharedRef;
use crate::params::{Global, Params};
use crate::presets::{self, Patch, BANKS, PER_BANK};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

pub const VW: f32 = 1600.0;
pub const VH: f32 = 700.0;

// palette
const PANEL: Color32 = Color32::from_rgb(22, 22, 24);
const PANEL_HI: Color32 = Color32::from_rgb(34, 34, 37);
const TEXT: Color32 = Color32::from_rgb(232, 230, 222);
const DIM: Color32 = Color32::from_rgb(150, 148, 140);
const ORANGE: Color32 = Color32::from_rgb(232, 112, 38);
const YELLOW: Color32 = Color32::from_rgb(236, 196, 62);
const WHITE_BTN: Color32 = Color32::from_rgb(226, 222, 208);
const GREY_BTN: Color32 = Color32::from_rgb(140, 140, 138);
const LED_ON: Color32 = Color32::from_rgb(255, 40, 30);
const LED_OFF: Color32 = Color32::from_rgb(70, 18, 16);
const BAR: Color32 = Color32::from_rgb(30, 31, 34);
const HDR_RED: Color32 = Color32::from_rgb(196, 48, 44);
const HDR_BLUE: Color32 = Color32::from_rgb(52, 92, 168);
const HDR_CREAM: Color32 = Color32::from_rgb(226, 220, 196);
const HDR_GREY: Color32 = Color32::from_rgb(96, 96, 98);
/// how hard the mouse and the PC keys play
const UI_VELOCITY: u8 = 100;
const ACCENT: Color32 = Color32::from_rgb(240, 130, 50);

struct Geo {
    origin: Pos2,
    s: f32,
}

impl Geo {
    fn p(&self, x: f32, y: f32) -> Pos2 {
        pos2(self.origin.x + x * self.s, self.origin.y + y * self.s)
    }
    fn r(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(self.p(x, y), vec2(w * self.s, h * self.s))
    }
    fn f(&self, size: f32) -> FontId {
        FontId::proportional(size * self.s)
    }
    fn mono(&self, size: f32) -> FontId {
        FontId::monospace(size * self.s)
    }
}

pub struct SynthApp {
    shared: SharedRef,
    params: Params,
    global: Global,
    patches: Vec<Patch>,
    bank: usize,
    patch: usize,
    manual: bool,
    write_armed: bool,
    hold: bool,
    lfo_trig: bool,
    key_transpose: bool,
    mouse_note: Option<u8>,
    pc_keys: HashMap<Key, u8>,
    pc_octave: i32,
    bend: f32,
    hover: String,
    message: Option<(String, Instant)>,
    sounding: [Option<u8>; VOICES],
    transpose: (i32, bool),
    level: f32,
    audio_status: String,
    audio_ok: bool,
    midi_status: String,
    midi_recent: bool,
    screenshot: Option<PathBuf>,
    frame: u32,
    shot_sent: bool,
    /// a sound loaded from the browser that is not one of the 56 memories: (bank, name, its settings)
    library: Option<(String, String, Params)>,
    browser_open: bool,
    /// 0 = the 56 memories, 1.. = a sound type of the library
    browser_bank: usize,
    browser_search: String,
    sound_library: Vec<presets::LibSound>,
    /// which envelope the ENV faders show: 0 = ENV-1, 1 = ENV-2
    env_page: u8,
}

impl SynthApp {
    pub fn new(shared: SharedRef, screenshot: Option<PathBuf>) -> Self {
        let patches = presets::load();
        let params = patches[0].params;
        {
            let mut s = shared.lock().unwrap();
            s.params = params;
        }
        SynthApp {
            shared,
            params,
            global: Global::default(),
            patches,
            bank: 0,
            patch: 0,
            manual: false,
            write_armed: false,
            hold: false,
            lfo_trig: false,
            key_transpose: false,
            mouse_note: None,
            pc_keys: HashMap::new(),
            pc_octave: 0,
            bend: 0.0,
            hover: String::new(),
            message: None,
            sounding: [None; VOICES],
            transpose: (0, false),
            level: 0.0,
            audio_status: String::new(),
            audio_ok: false,
            midi_status: String::new(),
            midi_recent: false,
            browser_open: screenshot.is_some() && std::env::var_os("LINUX_J60_SHOT_BROWSER").is_some(),
            screenshot,
            frame: 0,
            shot_sent: false,
            library: None,
            browser_bank: 0,
            browser_search: String::new(),
            sound_library: presets::library(),
            env_page: 0,
        }
    }

    fn send(&self, ev: Event) {
        self.shared.lock().unwrap().events.push(ev);
    }

    fn slot(&self) -> usize {
        self.bank * PER_BANK + self.patch
    }

    fn select_patch(&mut self, bank: usize, patch: usize) {
        self.bank = bank.min(BANKS - 1);
        self.patch = patch.min(PER_BANK - 1);
        self.manual = false;
        self.library = None;
        self.params = self.patches[self.slot()].params;
    }

    fn load_library(&mut self, bank: &str, patch: &Patch) {
        self.manual = false;
        self.write_armed = false;
        self.params = patch.params;
        self.library = Some((bank.to_string(), patch.name.clone(), patch.params));
    }

    fn step_patch(&mut self, d: i32) {
        let n = (BANKS * PER_BANK) as i32;
        let i = (self.slot() as i32 + d).rem_euclid(n) as usize;
        self.select_patch(i / PER_BANK, i % PER_BANK);
    }

    fn notify(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), Instant::now()));
    }

    fn write_to(&mut self, bank: usize, patch: usize) {
        let i = bank * PER_BANK + patch;
        let name = if let Some((_, n, _)) = &self.library {
            n.clone()
        } else if self.manual {
            format!("Manual {}{}", bank + 1, patch + 1)
        } else {
            self.patches[self.slot()].name.clone()
        };
        self.library = None;
        self.patches[i] = Patch { name, params: self.params };
        self.bank = bank;
        self.patch = patch;
        self.manual = false;
        self.write_armed = false;
        match presets::save(&self.patches) {
            Ok(()) => self.notify(format!("Sound written to memory {}{}", bank + 1, patch + 1)),
            Err(e) => self.notify(format!("Could not save: {e}")),
        }
    }

    fn apply_cc(&mut self, cc: u8, v: u8) {
        let x = v as f32 / 127.0;
        let p = &mut self.params;
        match cc {
            7 => self.global.volume = x,
            70 => p.vcf_env = x,
            71 => p.vcf_res = x,
            72 => p.env_r = x,
            73 => p.env_a = x,
            74 => p.vcf_freq = x,
            75 => p.env_d = x,
            76 => p.lfo_rate = x,
            77 => p.lfo_delay = x,
            78 => p.dco_lfo = x,
            79 => p.dco_pwm = x,
            80 => p.sub = x,
            81 => p.noise = x,
            82 => p.vcf_lfo = x,
            83 => p.vcf_kybd = x,
            84 => p.vca_level = x,
            85 => p.env_s = x,
            86 => p.arp_rate = x,
            _ => {}
        }
    }

    fn sync_from_engine(&mut self) {
        let (ccs, program) = {
            let mut s = self.shared.lock().unwrap();
            self.sounding = s.sounding;
            self.transpose = s.transpose;
            self.level = s.level;
            self.audio_status = s.audio_status.clone();
            self.audio_ok = s.audio_ok;
            self.midi_status = s.midi_status.clone();
            self.midi_recent = s.midi_activity.map(|t| t.elapsed().as_millis() < 120).unwrap_or(false);
            if !s.audio_ok && (self.screenshot.is_some() || s.audio_status.starts_with("No audio")) {
                s.events.clear();
            }
            if let Some(t) = s.midi_tempo.take() {
                self.global.tempo = t.clamp(30.0, 300.0);
                s.global.tempo = self.global.tempo;
            }
            (std::mem::take(&mut s.midi_cc), s.midi_program.take())
        };
        for (cc, v) in ccs {
            self.apply_cc(cc, v);
        }
        if let Some(pg) = program {
            let i = pg as usize % (BANKS * PER_BANK);
            self.select_patch(i / PER_BANK, i % PER_BANK);
        }
    }

    fn sync_to_engine(&self) {
        let mut s = self.shared.lock().unwrap();
        s.params = self.params;
        s.global = self.global;
    }

    fn handle_pc_keys(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let map: [(Key, i32); 17] = [
            (Key::A, 0), (Key::W, 1), (Key::S, 2), (Key::E, 3), (Key::D, 4), (Key::F, 5),
            (Key::T, 6), (Key::G, 7), (Key::Y, 8), (Key::H, 9), (Key::U, 10), (Key::J, 11),
            (Key::K, 12), (Key::O, 13), (Key::L, 14), (Key::P, 15), (Key::Semicolon, 16),
        ];
        let events = ctx.input(|i| i.events.clone());
        let focused = ctx.input(|i| i.focused);
        if !focused && !self.pc_keys.is_empty() {
            for (_, n) in self.pc_keys.drain() {
                self.shared.lock().unwrap().events.push(Event::NoteOff(n));
            }
        }
        for ev in events {
            if let egui::Event::Key { key, pressed, repeat, .. } = ev {
                if repeat {
                    continue;
                }
                if pressed && key == Key::Z {
                    self.pc_octave = (self.pc_octave - 1).max(-3);
                    continue;
                }
                if pressed && key == Key::X {
                    self.pc_octave = (self.pc_octave + 1).min(3);
                    continue;
                }
                if let Some((_, off)) = map.iter().find(|(k, _)| *k == key) {
                    if pressed {
                        if !self.pc_keys.contains_key(&key) {
                            let n = (60 + self.pc_octave * 12 + off).clamp(0, 127) as u8;
                            self.pc_keys.insert(key, n);
                            self.send(Event::NoteOn(n, UI_VELOCITY));
                        }
                    } else if let Some(n) = self.pc_keys.remove(&key) {
                        self.send(Event::NoteOff(n));
                    }
                }
            }
        }
    }

    fn handle_screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot.clone() else { return };
        self.frame += 1;
        ctx.request_repaint();
        if self.frame >= 120 && !self.shot_sent {
            self.shot_sent = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        let shots: Vec<_> = ctx.input(|i| {
            i.raw
                .events
                .iter()
                .filter_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None })
                .collect()
        });
        if let Some(img) = shots.into_iter().next() {
            let [w, h] = img.size;
            let mut bytes = Vec::with_capacity(w * h * 4);
            for px in &img.pixels {
                bytes.extend_from_slice(&px.to_array());
            }
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            match image::save_buffer(&path, &bytes, w as u32, h as u32, image::ColorType::Rgba8) {
                Ok(()) => eprintln!("screenshot saved to {}", path.display()),
                Err(e) => eprintln!("could not save screenshot: {e}"),
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.frame > 600 {
            eprintln!("screenshot did not arrive");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

enum BrowserAction {
    Memory(usize, bool),
    Library(usize, bool),
}

impl SynthApp {
    /// The patch browser window: the 56 memories and the sound library, sorted by type.
    fn draw_browser(&mut self, ctx: &egui::Context) {
        if !self.browser_open {
            return;
        }
        let mut open = true;
        let mut action = None;
        let screen = ctx.screen_rect();
        let size = vec2(760.0_f32.min(screen.width() - 40.0), 470.0_f32.min(screen.height() - 60.0));
        let current_slot = if self.manual || self.library.is_some() { None } else { Some(self.slot()) };
        let current_lib = self.library.as_ref().map(|(b, n, _)| (b.clone(), n.clone()));
        let lib = &self.sound_library;
        let cats = presets::categories();
        let patches = &self.patches;
        let search = &mut self.browser_search;
        let browser_bank = &mut self.browser_bank;
        egui::Window::new("Patch Browser")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size(size)
            .default_pos(screen.center() - size * 0.5)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Search");
                    ui.add(egui::TextEdit::singleline(search).hint_text("name, e.g. bass, pad, brass…").desired_width(260.0));
                    if !search.is_empty() && ui.button("Clear").clicked() {
                        search.clear();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(format!("{} sounds", lib.len())).color(DIM));
                    });
                });
                ui.separator();
                let list_h = (size.y - 110.0).max(150.0);
                ui.horizontal_top(|ui| {
                    // ---- banks
                    ui.vertical(|ui| {
                        ui.set_width(230.0);
                        egui::ScrollArea::vertical().id_salt("banks").max_height(list_h).show(ui, |ui| {
                            ui.label(egui::RichText::new("LINUX-J60").strong().color(ACCENT));
                            if ui.selectable_label(*browser_bank == 0, "Memory  (banks 1-7 × 8)").clicked() {
                                *browser_bank = 0;
                            }
                            ui.add_space(8.0);
                            ui.label(egui::RichText::new("LIBRARY").strong().color(ACCENT));
                            for (c, name) in cats.iter().enumerate() {
                                let n = lib.iter().filter(|x| x.category == c).count();
                                if ui.selectable_label(*browser_bank == c + 1, format!("{name}  ({n})")).clicked() {
                                    *browser_bank = c + 1;
                                }
                            }
                        });
                    });
                    ui.add_space(10.0);
                    // ---- patches
                    ui.vertical(|ui| {
                        egui::ScrollArea::vertical().id_salt("patches").max_height(list_h).auto_shrink([false, false]).show(ui, |ui| {
                            let q = search.trim().to_lowercase();
                            let hit = |name: &str| q.is_empty() || name.to_lowercase().contains(&q);
                            let row = |ui: &mut egui::Ui, on: bool, tag: String, name: &str, extra: &str| -> (bool, bool) {
                                let mut text = egui::text::LayoutJob::default();
                                text.append(&format!("{tag:>4}   "), 0.0, egui::TextFormat { font_id: FontId::monospace(13.0), color: ACCENT, ..Default::default() });
                                text.append(name, 0.0, egui::TextFormat { font_id: FontId::proportional(14.0), color: TEXT, ..Default::default() });
                                if !extra.is_empty() {
                                    text.append(&format!("   {extra}"), 0.0, egui::TextFormat { font_id: FontId::proportional(11.0), color: DIM, ..Default::default() });
                                }
                                let r = ui
                                    .with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| ui.add(egui::SelectableLabel::new(on, text)))
                                    .inner;
                                (r.clicked(), r.double_clicked())
                            };
                            let mut shown = 0;
                            let show_memory = !q.is_empty() || *browser_bank == 0;
                            if show_memory {
                                for (i, pt) in patches.iter().enumerate() {
                                    if !hit(&pt.name) {
                                        continue;
                                    }
                                    shown += 1;
                                    let tag = format!("{}{}", i / PER_BANK + 1, i % PER_BANK + 1);
                                    let extra = if q.is_empty() { "" } else { "Memory" };
                                    let (c, dc) = row(ui, current_slot == Some(i), tag, &pt.name, extra);
                                    if c || dc {
                                        action = Some(BrowserAction::Memory(i, dc));
                                    }
                                }
                            }
                            let mut count = 0;
                            for (k, x) in lib.iter().enumerate() {
                                if q.is_empty() && *browser_bank != x.category + 1 {
                                    continue;
                                }
                                let pt = &x.patch;
                                let cat = cats.get(x.category).copied().unwrap_or("");
                                if !hit(&pt.name) && !hit(cat) {
                                    continue;
                                }
                                shown += 1;
                                count = if q.is_empty() { count + 1 } else { shown };
                                let on = current_lib.as_ref().map(|(c, n)| c == cat && *n == pt.name).unwrap_or(false);
                                let extra = if q.is_empty() { "" } else { cat };
                                let (c, dc) = row(ui, on, format!("{count:03}"), &pt.name, extra);
                                if c || dc {
                                    action = Some(BrowserAction::Library(k, dc));
                                }
                            }
                            if shown == 0 {
                                ui.label(egui::RichText::new("Nothing matches.").weak());
                            }
                        });
                    });
                });
                ui.separator();
                ui.label(
                    egui::RichText::new("Click a sound to load it · double-click to load and close · press WRITE to keep a library sound in a memory")
                        .small()
                        .color(DIM),
                );
            });
        if !open {
            self.browser_open = false;
        }
        match action {
            Some(BrowserAction::Memory(i, close)) => {
                self.write_armed = false;
                self.select_patch(i / PER_BANK, i % PER_BANK);
                if close {
                    self.browser_open = false;
                }
            }
            Some(BrowserAction::Library(k, close)) => {
                if let Some(x) = self.sound_library.get(k) {
                    let cat = presets::categories().get(x.category).copied().unwrap_or("").to_string();
                    let patch = x.patch.clone();
                    self.load_library(&cat, &patch);
                    self.notify(format!("Loaded \"{}\" ({cat})", patch.name));
                }
                if close {
                    self.browser_open = false;
                }
            }
            None => {}
        }
    }
}

// ------------------------------------------------------------ widgets

fn header(ui: &egui::Ui, g: &Geo, x: f32, w: f32, title: &str, color: Color32) {
    let painter = ui.painter();
    let r = g.r(x, 58.0, w, 20.0);
    painter.rect_filled(r, CornerRadius::ZERO, color);
    let tc = if color == HDR_CREAM { Color32::from_rgb(30, 30, 30) } else { Color32::WHITE };
    painter.text(r.center(), Align2::CENTER_CENTER, title, FontId::proportional(13.0 * g.s), tc);
    // matching line under the section, like the original panel
    painter.rect_filled(g.r(x, 328.0, w, 4.0), CornerRadius::ZERO, color);
}

fn label(ui: &egui::Ui, g: &Geo, x: f32, y: f32, text: &str) {
    let painter = ui.painter();
    for (i, line) in text.split('\n').enumerate() {
        painter.text(g.p(x, y + i as f32 * 11.0), Align2::CENTER_CENTER, line, g.f(9.5), TEXT);
    }
}

const SL_TOP: f32 = 128.0;
const SL_H: f32 = 170.0;

/// A vertical fader. Returns true when the value changed.
fn vslider(
    ui: &mut egui::Ui,
    g: &Geo,
    hover: &mut String,
    x: f32,
    name: &str,
    value: &mut f32,
    default: f32,
    ticks: bool,
) -> bool {
    let top = SL_TOP;
    label(ui, g, x, 98.0, name);
    let area = g.r(x - 15.0, top - 8.0, 30.0, SL_H + 16.0);
    let id = ui.id().with(("slider", name, x as i32));
    let resp = ui.interact(area, id, Sense::click_and_drag());
    let mut changed = false;
    if resp.dragged() {
        let fine = ui.input(|i| i.modifiers.shift);
        let k = if fine { 0.2 } else { 1.0 };
        let dv = -resp.drag_delta().y / (SL_H * g.s) * k;
        if dv != 0.0 {
            *value = (*value + dv).clamp(0.0, 1.0);
            changed = true;
        }
    }
    if resp.double_clicked() {
        *value = default;
        changed = true;
    }
    if resp.hovered() {
        let sc = ui.input(|i| i.raw_scroll_delta.y);
        if sc != 0.0 {
            *value = (*value + sc.signum() * 0.02).clamp(0.0, 1.0);
            changed = true;
        }
        *hover = format!("{} · {:.1}   (drag; Shift = fine; double-click = reset)", name.replace('\n', " "), *value * 10.0);
    }
    let painter = ui.painter();
    // tick marks and numbers
    if ticks {
        for i in 0..=10 {
            let y = top + SL_H - SL_H * i as f32 / 10.0;
            let w = if i % 5 == 0 { 7.0 } else { 4.0 };
            painter.line_segment([g.p(x - 14.0, y), g.p(x - 14.0 + w, y)], Stroke::new(1.0 * g.s, DIM));
            if i % 2 == 0 {
                painter.text(g.p(x - 19.0, y), Align2::RIGHT_CENTER, format!("{i}"), g.f(7.5), DIM);
            }
        }
    } else {
        for i in 0..=10 {
            let y = top + SL_H - SL_H * i as f32 / 10.0;
            painter.line_segment([g.p(x - 12.0, y), g.p(x - 8.0, y)], Stroke::new(1.0 * g.s, Color32::from_gray(90)));
        }
    }
    // slot
    let slot = g.r(x - 2.5, top - 4.0, 5.0, SL_H + 8.0);
    painter.rect_filled(slot, CornerRadius::same((2.0 * g.s) as u8), Color32::from_gray(4));
    painter.rect_stroke(slot, CornerRadius::same((2.0 * g.s) as u8), Stroke::new(1.0_f32, Color32::from_gray(60)), StrokeKind::Outside);
    // cap: dark with a white line
    let cy = top + SL_H - SL_H * *value;
    let cap = g.r(x - 10.0, cy - 10.0, 20.0, 20.0);
    let hot = resp.hovered() || resp.dragged();
    let rad = CornerRadius::same((2.0 * g.s) as u8);
    painter.rect_filled(cap.translate(vec2(1.5 * g.s, 2.5 * g.s)), rad, Color32::from_black_alpha(170));
    painter.rect_filled(cap, rad, if hot { Color32::from_gray(58) } else { Color32::from_gray(38) });
    painter.rect_filled(g.r(x - 10.0, cy - 10.0, 20.0, 7.0), rad, if hot { Color32::from_gray(74) } else { Color32::from_gray(54) });
    painter.rect_stroke(cap, rad, Stroke::new(1.0_f32, Color32::from_gray(12)), StrokeKind::Inside);
    painter.line_segment([g.p(x - 9.0, cy), g.p(x + 9.0, cy)], Stroke::new(2.0 * g.s, Color32::from_gray(245)));
    changed
}

/// A vertical slide switch with n labelled positions (position 0 at the bottom).
fn switch(
    ui: &mut egui::Ui,
    g: &Geo,
    hover: &mut String,
    x: f32,
    name: &str,
    labels: &[&str],
    value: &mut u8,
) -> bool {
    let n = labels.len();
    let step = 26.0;
    let h = step * (n as f32 - 1.0) + 22.0;
    let top = SL_TOP + (SL_H - h) * 0.5;
    label(ui, g, x + 12.0, 98.0, name);
    let slot = g.r(x - 7.0, top, 14.0, h);
    let area = g.r(x - 12.0, top - 4.0, 52.0, h + 8.0);
    let resp = ui.interact(area, ui.id().with(("switch", name, x as i32)), Sense::click_and_drag());
    let mut changed = false;
    if resp.clicked() || resp.dragged() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let rel = ((pos.y - slot.top()) / g.s - 11.0) / step;
            let idx = (n as f32 - 1.0 - rel).round().clamp(0.0, n as f32 - 1.0) as u8;
            if idx != *value {
                *value = idx;
                changed = true;
            }
        }
    }
    if resp.hovered() {
        *hover = format!("{} · {}", name.replace('\n', " "), labels[*value as usize]);
    }
    let painter = ui.painter();
    painter.rect_filled(slot, CornerRadius::same((2.0 * g.s) as u8), Color32::from_gray(6));
    painter.rect_stroke(slot, CornerRadius::same((2.0 * g.s) as u8), Stroke::new(1.0_f32, Color32::from_gray(80)), StrokeKind::Outside);
    for (i, l) in labels.iter().enumerate() {
        let y = top + 11.0 + step * (n - 1 - i) as f32;
        let col = if i as u8 == *value { TEXT } else { DIM };
        painter.text(g.p(x + 12.0, y), Align2::LEFT_CENTER, *l, g.f(9.0), col);
    }
    let y = top + 11.0 + step * (n as f32 - 1.0 - *value as f32);
    let lever = g.r(x - 6.0, y - 8.0, 12.0, 16.0);
    painter.rect_filled(lever, CornerRadius::same((2.0 * g.s) as u8), Color32::from_gray(205));
    painter.line_segment([g.p(x - 5.0, y), g.p(x + 5.0, y)], Stroke::new(1.0 * g.s, Color32::from_gray(60)));
    changed
}

/// A square push button with an LED above it.
fn button(
    ui: &mut egui::Ui,
    g: &Geo,
    hover: &mut String,
    x: f32,
    y: f32,
    w: f32,
    color: Color32,
    lit: bool,
    tip: &str,
) -> egui::Response {
    let r = g.r(x - w * 0.5, y, w, 22.0);
    let resp = ui.interact(r.expand(2.0), ui.id().with(("btn", tip, x as i32, y as i32)), Sense::click());
    if resp.hovered() {
        *hover = tip.to_string();
    }
    let painter = ui.painter();
    let led = g.p(x, y - 10.0);
    painter.circle_filled(led, 3.2 * g.s, if lit { LED_ON } else { LED_OFF });
    if lit {
        painter.circle_filled(led, 6.0 * g.s, Color32::from_rgba_unmultiplied(255, 40, 30, 40));
    }
    let pressed = resp.is_pointer_button_down_on();
    let rr = if pressed { r.translate(vec2(0.0, 1.0 * g.s)) } else { r };
    painter.rect_filled(r.translate(vec2(1.0 * g.s, 2.5 * g.s)), CornerRadius::same((2.0 * g.s) as u8), Color32::from_black_alpha(160));
    let c = if resp.hovered() { color.gamma_multiply(1.08) } else { color };
    painter.rect_filled(rr, CornerRadius::same((2.0 * g.s) as u8), c);
    painter.line_segment([rr.left_top() + vec2(2.0, 2.0), rr.right_top() + vec2(-2.0, 2.0)], Stroke::new(1.0 * g.s, Color32::from_white_alpha(70)));
    resp
}

fn knob(ui: &mut egui::Ui, g: &Geo, hover: &mut String, cx: f32, cy: f32, r: f32, name: &str, value: &mut f32, default: f32) -> bool {
    let rect = g.r(cx - r, cy - r, 2.0 * r, 2.0 * r);
    let resp = ui.interact(rect, ui.id().with(("knob", name)), Sense::click_and_drag());
    let mut changed = false;
    if resp.dragged() {
        let d = (resp.drag_delta().x - resp.drag_delta().y) / (200.0 * g.s);
        if d != 0.0 {
            *value = (*value + d).clamp(0.0, 1.0);
            changed = true;
        }
    }
    if resp.double_clicked() {
        *value = default;
        changed = true;
    }
    if resp.hovered() {
        let sc = ui.input(|i| i.raw_scroll_delta.y);
        if sc != 0.0 {
            *value = (*value + sc.signum() * 0.02).clamp(0.0, 1.0);
            changed = true;
        }
        *hover = format!("{name} · {:.1}", *value * 10.0);
    }
    let painter = ui.painter();
    let c = rect.center();
    let rr = r * g.s;
    // scale dots
    for i in 0..=10 {
        let a = (-225.0 + 270.0 * i as f32 / 10.0).to_radians();
        let p = c + vec2(a.cos(), a.sin()) * (rr + 5.0 * g.s);
        painter.circle_filled(p, 1.1 * g.s, DIM);
    }
    painter.circle_filled(c + vec2(1.0, 2.0) * g.s, rr, Color32::from_black_alpha(150));
    painter.circle_filled(c, rr, Color32::from_gray(30));
    painter.circle_stroke(c, rr, Stroke::new(1.5 * g.s, Color32::from_gray(90)));
    painter.circle_filled(c, rr * 0.72, Color32::from_gray(45));
    let a = (-225.0 + 270.0 * *value).to_radians();
    let dir = vec2(a.cos(), a.sin());
    painter.line_segment([c + dir * rr * 0.25, c + dir * rr * 0.92], Stroke::new(2.2 * g.s, TEXT));
    painter.text(g.p(cx, cy + r + 13.0), Align2::CENTER_CENTER, name, g.f(9.0), TEXT);
    changed
}

/// A small horizontal fader for the strip under the panel (label on its left).
fn mini_slider(ui: &mut egui::Ui, g: &Geo, hover: &mut String, x: f32, y: f32, w: f32, name: &str, v: &mut f32, default: f32, tip: &str) {
    let painter = ui.painter().clone();
    painter.text(g.p(x - 7.0, y), Align2::RIGHT_CENTER, name, g.f(8.5), TEXT);
    let r = g.r(x, y - 7.0, w, 14.0);
    let resp = ui.interact(r, ui.id().with(("mini", name, x as i32, y as i32)), Sense::click_and_drag());
    if resp.dragged() {
        *v = (*v + resp.drag_delta().x / (w * g.s)).clamp(0.0, 1.0);
    }
    if resp.double_clicked() {
        *v = default;
    }
    if resp.hovered() {
        let sc = ui.input(|i| i.raw_scroll_delta.y);
        if sc != 0.0 {
            *v = (*v + sc.signum() * 0.02).clamp(0.0, 1.0);
        }
        *hover = format!("{tip} · {:.1}", *v * 10.0);
    }
    painter.rect_filled(g.r(x, y - 2.0, w, 4.0), CornerRadius::same(1), Color32::from_gray(4));
    painter.rect_filled(g.r(x, y - 1.0, w * *v, 2.0), CornerRadius::same(1), ACCENT.gamma_multiply(0.6));
    let cx = x + w * *v;
    let col = if resp.hovered() || resp.dragged() { Color32::from_gray(245) } else { Color32::from_gray(215) };
    painter.rect_filled(g.r(cx - 4.0, y - 6.0, 8.0, 12.0), CornerRadius::same(2), col);
}

/// A row of small segment buttons, one of them lit.
fn mini_choice(ui: &mut egui::Ui, g: &Geo, hover: &mut String, x: f32, y: f32, name: &str, opts: &[&str], w: f32, v: &mut u8, tip: &str) {
    let painter = ui.painter().clone();
    if !name.is_empty() {
        painter.text(g.p(x - 7.0, y), Align2::RIGHT_CENTER, name, g.f(8.5), TEXT);
    }
    for (i, o) in opts.iter().enumerate() {
        let r = g.r(x + i as f32 * (w + 2.0), y - 7.0, w, 14.0);
        let resp = ui.interact(r, ui.id().with(("choice", name, x as i32, y as i32, i)), Sense::click());
        let on = *v as usize == i;
        if resp.clicked() {
            *v = i as u8;
        }
        if resp.hovered() {
            *hover = format!("{tip} · {o}");
        }
        let fill = if on { ACCENT } else if resp.hovered() { Color32::from_gray(52) } else { Color32::from_gray(34) };
        painter.rect_filled(r, CornerRadius::same(2), fill);
        painter.text(r.center(), Align2::CENTER_CENTER, *o, g.f(7.5), if on { Color32::from_gray(15) } else { TEXT });
    }
}

/// A small on/off segment.
fn mini_toggle(ui: &mut egui::Ui, g: &Geo, hover: &mut String, x: f32, y: f32, w: f32, name: &str, v: &mut bool, tip: &str) {
    let painter = ui.painter().clone();
    let r = g.r(x, y - 7.0, w, 14.0);
    let resp = ui.interact(r, ui.id().with(("toggle", name, x as i32, y as i32)), Sense::click());
    if resp.clicked() {
        *v = !*v;
    }
    if resp.hovered() {
        *hover = format!("{tip} · {}", if *v { "on" } else { "off" });
    }
    let fill = if *v { ACCENT } else if resp.hovered() { Color32::from_gray(52) } else { Color32::from_gray(34) };
    painter.rect_filled(r, CornerRadius::same(2), fill);
    painter.text(r.center(), Align2::CENTER_CENTER, name, g.f(7.5), if *v { Color32::from_gray(15) } else { TEXT });
}

fn wood(ui: &egui::Ui, rect: Rect) {
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(3), Color32::from_rgb(96, 52, 28));
    let n = 9;
    for i in 0..n {
        let t = i as f32 / n as f32;
        let x = rect.left() + rect.width() * (0.1 + 0.8 * t);
        let shade = if i % 2 == 0 { Color32::from_rgba_unmultiplied(40, 18, 6, 70) } else { Color32::from_rgba_unmultiplied(160, 100, 60, 40) };
        let wob = (t * 17.0).sin() * rect.width() * 0.05;
        painter.line_segment([pos2(x, rect.top()), pos2(x + wob, rect.bottom())], Stroke::new(rect.width() * 0.06, shade));
    }
    painter.rect_stroke(rect, CornerRadius::same(3), Stroke::new(1.0_f32, Color32::from_rgb(50, 25, 10)), StrokeKind::Inside);
}

fn is_black(n: u8) -> bool {
    matches!(n % 12, 1 | 3 | 6 | 8 | 10)
}

// ------------------------------------------------------------ the app

impl eframe::App for SynthApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_screenshot(ctx);
        self.sync_from_engine();
        self.handle_pc_keys(ctx);

        let before_p = self.params;
        let before_g = self.global;
        let mut hover = String::new();

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::from_rgb(10, 10, 11)))
            .show(ctx, |ui| {
                let avail = ui.max_rect();
                let s = (avail.width() / VW).min(avail.height() / VH);
                let size = vec2(VW * s, VH * s);
                let origin = avail.center() - size * 0.5;
                let g = Geo { origin, s };
                self.draw(ui, &g, &mut hover);
            });

        self.draw_browser(ctx);

        if self.params != before_p || self.global != before_g {
            self.sync_to_engine();
        }
        self.hover = hover;
        if self.screenshot.is_none() {
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
        }
    }
}

impl SynthApp {
    fn draw(&mut self, ui: &mut egui::Ui, g: &Geo, hover: &mut String) {
        let full = g.r(0.0, 0.0, VW, VH);
        let painter = ui.painter().clone();
        painter.rect_filled(full, CornerRadius::ZERO, PANEL);

        self.draw_top_bar(ui, g, hover);

        // wooden end cheeks
        wood(ui, g.r(0.0, 44.0, 24.0, 620.0));
        wood(ui, g.r(VW - 24.0, 44.0, 24.0, 620.0));

        // panel surface with a soft gradient line at the top
        let surf = g.r(24.0, 44.0, VW - 48.0, 300.0);
        painter.rect_filled(surf, CornerRadius::ZERO, PANEL);
        painter.line_segment([g.p(24.0, 44.5), g.p(VW - 24.0, 44.5)], Stroke::new(1.0 * g.s, PANEL_HI));

        self.draw_panel(ui, g, hover);
        self.draw_lower(ui, g, hover);
        self.draw_keyboard(ui, g, hover);
        self.draw_status_bar(ui, g);
    }

    fn draw_top_bar(&mut self, ui: &mut egui::Ui, g: &Geo, hover: &mut String) {
        let painter = ui.painter().clone();
        let bar = g.r(0.0, 0.0, VW, 44.0);
        painter.rect_filled(bar, CornerRadius::ZERO, BAR);
        painter.line_segment([g.p(0.0, 44.0), g.p(VW, 44.0)], Stroke::new(1.0_f32, Color32::from_gray(8)));
        painter.text(g.p(24.0, 22.0), Align2::LEFT_CENTER, "LINUX-J60", FontId::proportional(20.0 * g.s), TEXT);
        painter.text(g.p(140.0, 23.0), Align2::LEFT_CENTER, "6-voice poly synth", g.f(11.0), DIM);

        // patch browser in the middle
        let cx = VW * 0.5;
        let field = g.r(cx - 200.0, 8.0, 400.0, 28.0);
        painter.rect_filled(field, CornerRadius::same((4.0 * g.s) as u8), Color32::from_gray(16));
        painter.rect_stroke(field, CornerRadius::same((4.0 * g.s) as u8), Stroke::new(1.0_f32, Color32::from_gray(60)), StrokeKind::Inside);
        let field_resp = ui.interact(field, ui.id().with("patch-field"), Sense::click());
        if field_resp.hovered() {
            painter.rect_stroke(field, CornerRadius::same((4.0 * g.s) as u8), Stroke::new(1.0_f32, ACCENT), StrokeKind::Inside);
            *hover = "Click to open the patch browser (the 56 memories and the sound library, sorted by type)".into();
        }
        if field_resp.clicked() {
            self.browser_open = !self.browser_open;
        }
        let (tag, name, edited) = if let Some((bank, name, orig)) = &self.library {
            ("LIB".to_string(), format!("{name}  · {bank}"), self.params != *orig)
        } else if self.manual {
            ("MAN".to_string(), "Manual (panel)".to_string(), false)
        } else {
            (
                format!("{}{}", self.bank + 1, self.patch + 1),
                self.patches[self.slot()].name.clone(),
                self.params != self.patches[self.slot()].params,
            )
        };
        painter.text(g.p(cx - 186.0, 22.0), Align2::LEFT_CENTER, &tag, g.mono(13.0), ACCENT);
        painter.text(
            g.p(cx - 140.0, 22.0),
            Align2::LEFT_CENTER,
            if edited { format!("{name}  (edited)") } else { name },
            g.f(14.0),
            TEXT,
        );
        // list icon on the right of the field
        for i in 0..3 {
            let y = 16.0 + i as f32 * 6.0;
            painter.line_segment([g.p(cx + 176.0, y), g.p(cx + 190.0, y)], Stroke::new(1.6 * g.s, if field_resp.hovered() { ACCENT } else { DIM }));
        }
        for (dx, d, sym) in [(-232.0, -1, "◀"), (232.0, 1, "▶")] {
            let r = g.r(cx + dx - 14.0, 8.0, 28.0, 28.0);
            let resp = ui.interact(r, ui.id().with(("nav", d)), Sense::click());
            let col = if resp.hovered() { Color32::from_gray(60) } else { Color32::from_gray(36) };
            painter.rect_filled(r, CornerRadius::same((4.0 * g.s) as u8), col);
            painter.text(r.center(), Align2::CENTER_CENTER, sym, g.f(13.0), TEXT);
            if resp.hovered() {
                *hover = if d < 0 { "Previous sound".into() } else { "Next sound".into() };
            }
            if resp.clicked() {
                self.step_patch(d);
            }
        }

        // status lights on the right
        let x = VW - 24.0;
        let audio_col = if self.audio_ok { Color32::from_rgb(80, 210, 110) } else { Color32::from_rgb(220, 70, 60) };
        let midi_col = if self.midi_recent { Color32::from_rgb(255, 190, 60) } else if self.midi_status.starts_with("MIDI:") { Color32::from_rgb(80, 210, 110) } else { Color32::from_gray(90) };
        let audio_txt = if self.audio_status.is_empty() { "…".to_string() } else { self.audio_status.clone() };
        let midi_txt: String = {
            let t = if self.midi_status.is_empty() { "MIDI…".to_string() } else { self.midi_status.clone() };
            if t.chars().count() > 34 { format!("{}…", t.chars().take(33).collect::<String>()) } else { t }
        };
        let r1 = painter.text(g.p(x, 15.0), Align2::RIGHT_CENTER, &audio_txt, g.f(10.5), TEXT);
        painter.circle_filled(pos2(r1.left() - 9.0 * g.s, r1.center().y), 4.0 * g.s, audio_col);
        let r2 = painter.text(g.p(x, 31.0), Align2::RIGHT_CENTER, &midi_txt, g.f(10.5), DIM);
        painter.circle_filled(pos2(r2.left() - 9.0 * g.s, r2.center().y), 4.0 * g.s, midi_col);
        let status_area = Rect::from_min_max(pos2(r2.left().min(r1.left()) - 16.0 * g.s, bar.top()), bar.right_bottom());
        if ui.rect_contains_pointer(status_area) {
            *hover = format!("{} · {} (MIDI keyboards connect by themselves)", self.audio_status, self.midi_status);
        }
    }

    fn draw_panel(&mut self, ui: &mut egui::Ui, g: &Geo, hover: &mut String) {
        let d = Params::default();
        let mut env_page = self.env_page;
        let p = &mut self.params;
        let mut events = Vec::new();

        // ---- far left: key transpose & hold
        header(ui, g, 28.0, 80.0, "KEY", HDR_GREY);
        {
            let lit = self.key_transpose;
            let blink = self.transpose.1 && (ui.input(|i| i.time) * 3.0).fract() < 0.5;
            if button(ui, g, hover, 48.0, 150.0, 28.0, WHITE_BTN, lit && !blink, "KEY TRANSPOSE · switch on and play a key: that key becomes the new C").clicked() {
                self.key_transpose = !self.key_transpose;
                events.push(Event::KeyTranspose(self.key_transpose));
            }
            label(ui, g, 48.0, 188.0, "KEY\nTRANSP.");
            if button(ui, g, hover, 88.0, 150.0, 28.0, YELLOW, self.hold, "HOLD · notes keep sounding after you let go of the keys").clicked() {
                self.hold = !self.hold;
                events.push(Event::Hold(self.hold));
            }
            label(ui, g, 88.0, 188.0, "HOLD");
            if self.transpose.0 != 0 {
                ui.painter().text(g.p(68.0, 230.0), Align2::CENTER_CENTER, format!("{:+}", self.transpose.0), g.mono(11.0), ACCENT);
            }
        }

        // ---- ARPEGGIO
        header(ui, g, 112.0, 174.0, "ARPEGGIO", HDR_CREAM);
        if button(ui, g, hover, 134.0, 150.0, 28.0, ORANGE, p.arp_on, "ARPEGGIO · plays the held notes one after another").clicked() {
            p.arp_on = !p.arp_on;
        }
        label(ui, g, 134.0, 188.0, "ON/OFF");
        {
            // UP on top, like the hardware
            let mut m = 2 - p.arp_mode;
            if switch(ui, g, hover, 168.0, "MODE", &["DOWN", "U&D", "UP"], &mut m) {
                p.arp_mode = 2 - m;
            }
        }
        switch(ui, g, hover, 218.0, "RANGE", &["1", "2", "3"], &mut p.arp_range);
        vslider(ui, g, hover, 268.0, "RATE", &mut p.arp_rate, d.arp_rate, true);

        // ---- LFO
        header(ui, g, 292.0, 126.0, "LFO", HDR_CREAM);
        vslider(ui, g, hover, 322.0, "RATE", &mut p.lfo_rate, d.lfo_rate, true);
        vslider(ui, g, hover, 354.0, "DELAY\nTIME", &mut p.lfo_delay, d.lfo_delay, false);
        {
            let mut m = if p.lfo_manual { 0 } else { 1 };
            if switch(ui, g, hover, 380.0, "TRIG\nMODE", &["MAN", "AUTO"], &mut m) {
                p.lfo_manual = m == 0;
            }
        }

        // ---- DCO
        header(ui, g, 424.0, 284.0, "DCO", HDR_BLUE);
        vslider(ui, g, hover, 452.0, "LFO", &mut p.dco_lfo, d.dco_lfo, true);
        vslider(ui, g, hover, 484.0, "PWM", &mut p.dco_pwm, d.dco_pwm, false);
        {
            let mut m = match p.pwm_mode { 0 => 2, 1 => 1, _ => 0 };
            if switch(ui, g, hover, 508.0, "PWM\nMODE", &["ENV", "MAN", "LFO"], &mut m) {
                p.pwm_mode = match m { 2 => 0, 1 => 1, _ => 2 };
            }
        }
        if button(ui, g, hover, 570.0, 150.0, 24.0, ORANGE, p.pulse, "Pulse wave (square / PWM)").clicked() {
            p.pulse = !p.pulse;
        }
        if button(ui, g, hover, 600.0, 150.0, 24.0, YELLOW, p.saw, "Sawtooth wave").clicked() {
            p.saw = !p.saw;
        }
        if button(ui, g, hover, 630.0, 150.0, 24.0, WHITE_BTN, p.sub_on, "Sub oscillator (one octave below)").clicked() {
            p.sub_on = !p.sub_on;
        }
        {
            let painter = ui.painter();
            let y = 192.0;
            let st = Stroke::new(1.3 * g.s, TEXT);
            // pulse
            painter.line_segment([g.p(562.0, y + 5.0), g.p(562.0, y - 5.0)], st);
            painter.line_segment([g.p(562.0, y - 5.0), g.p(570.0, y - 5.0)], st);
            painter.line_segment([g.p(570.0, y - 5.0), g.p(570.0, y + 5.0)], st);
            painter.line_segment([g.p(570.0, y + 5.0), g.p(578.0, y + 5.0)], st);
            // saw
            painter.line_segment([g.p(593.0, y + 5.0), g.p(607.0, y - 5.0)], st);
            painter.line_segment([g.p(607.0, y - 5.0), g.p(607.0, y + 5.0)], st);
            label(ui, g, 630.0, 192.0, "SUB");
        }
        // RANGE: the oscillator's footage (8' = normal pitch), as in the reference synth
        label(ui, g, 600.0, 232.0, "RANGE");
        for (i, l) in ["64", "32", "16", "8", "4", "2"].iter().enumerate() {
            let x = 559.0 + i as f32 * 14.0;
            let r = g.r(x - 6.5, 244.0, 13.0, 16.0);
            let resp = ui.interact(r, ui.id().with(("range", i)), Sense::click());
            let on = p.dco_range == i as u8;
            if resp.clicked() {
                p.dco_range = i as u8;
            }
            if resp.hovered() {
                *hover = format!("RANGE · {l}' (8' is normal pitch; each step is one octave)");
            }
            let painter = ui.painter();
            painter.rect_filled(r, CornerRadius::same((2.0 * g.s) as u8), if on { Color32::from_gray(205) } else { Color32::from_gray(10) });
            painter.rect_stroke(r, CornerRadius::same((2.0 * g.s) as u8), Stroke::new(1.0_f32, Color32::from_gray(80)), StrokeKind::Inside);
            painter.text(r.center(), Align2::CENTER_CENTER, *l, g.f(7.5), if on { Color32::BLACK } else { DIM });
        }
        vslider(ui, g, hover, 664.0, "SUB", &mut p.sub, d.sub, false);
        vslider(ui, g, hover, 694.0, "NOISE", &mut p.noise, d.noise, false);

        // ---- HPF
        header(ui, g, 712.0, 50.0, "HPF", HDR_RED);
        switch(ui, g, hover, 728.0, "FREQ", &["0", "1", "2", "3"], &mut p.hpf);

        // ---- VCF
        header(ui, g, 766.0, 226.0, "VCF", HDR_RED);
        vslider(ui, g, hover, 794.0, "FREQ", &mut p.vcf_freq, d.vcf_freq, true);
        vslider(ui, g, hover, 826.0, "RES", &mut p.vcf_res, d.vcf_res, false);
        {
            let mut m = if p.vcf_env_neg { 0 } else { 1 };
            if switch(ui, g, hover, 850.0, "ENV", &["", ""], &mut m) {
                p.vcf_env_neg = m == 0;
            }
            // envelope pictograms: normal on top, inverted below
            let painter = ui.painter();
            let st = Stroke::new(1.2 * g.s, TEXT);
            let shape = |y: f32, inv: bool| {
                let k = if inv { -1.0 } else { 1.0 };
                let pts = [(0.0, 0.0), (4.0, -8.0), (8.0, -4.0), (13.0, -4.0), (17.0, 0.0)];
                let base = if inv { y - 4.0 } else { y + 4.0 };
                for w in pts.windows(2) {
                    painter.line_segment(
                        [g.p(862.0 + w[0].0, base + k * w[0].1), g.p(862.0 + w[1].0, base + k * w[1].1)],
                        st,
                    );
                }
            };
            let top = SL_TOP + (SL_H - 48.0) * 0.5;
            shape(top + 11.0, false);
            shape(top + 37.0, true);
        }
        vslider(ui, g, hover, 908.0, "ENV", &mut p.vcf_env, d.vcf_env, false);
        vslider(ui, g, hover, 940.0, "LFO", &mut p.vcf_lfo, d.vcf_lfo, false);
        vslider(ui, g, hover, 972.0, "KYBD", &mut p.vcf_kybd, d.vcf_kybd, false);

        // ---- VCA
        header(ui, g, 996.0, 84.0, "VCA", HDR_RED);
        {
            let mut m = if p.vca_gate { 0 } else if p.vca_env2 { 1 } else { 2 };
            if switch(ui, g, hover, 1010.0, "MODE", &["GATE", "ENV 2", "ENV"], &mut m) {
                p.vca_gate = m == 0;
                p.vca_env2 = m == 1;
            }
        }
        vslider(ui, g, hover, 1062.0, "LEVEL", &mut p.vca_level, d.vca_level, false);

        // ---- ENV
        header(ui, g, 1084.0, 140.0, if env_page == 0 { "ENV" } else { "ENV 2" }, HDR_RED);
        // two small tabs in the header: ENV-1 (filter + VCA) and the extra ENV-2 (VCA only)
        for (i, t) in ["1", "2"].iter().enumerate() {
            let r = g.r(1188.0 + i as f32 * 17.0, 60.0, 15.0, 16.0);
            let resp = ui.interact(r, ui.id().with(("envpage", i)), Sense::click());
            if resp.clicked() {
                env_page = i as u8;
            }
            if resp.hovered() {
                *hover = if i == 0 {
                    "ENV-1 · drives the filter, and the VCA in ENV mode".into()
                } else {
                    "ENV-2 · a second envelope for the VCA (VCA MODE = ENV 2)".into()
                };
            }
            let on = env_page == i as u8;
            let painter = ui.painter();
            painter.rect_filled(r, CornerRadius::same((2.0 * g.s) as u8), if on { Color32::from_gray(235) } else { Color32::from_rgb(120, 28, 26) });
            painter.text(r.center(), Align2::CENTER_CENTER, *t, g.f(9.0), if on { Color32::BLACK } else { Color32::from_gray(220) });
        }
        if env_page == 0 {
            vslider(ui, g, hover, 1114.0, "A", &mut p.env_a, d.env_a, true);
            vslider(ui, g, hover, 1146.0, "D", &mut p.env_d, d.env_d, false);
            vslider(ui, g, hover, 1178.0, "S", &mut p.env_s, d.env_s, false);
            vslider(ui, g, hover, 1210.0, "R", &mut p.env_r, d.env_r, false);
        } else {
            vslider(ui, g, hover, 1114.0, "A ", &mut p.env2_a, d.env2_a, true);
            vslider(ui, g, hover, 1146.0, "D ", &mut p.env2_d, d.env2_d, false);
            vslider(ui, g, hover, 1178.0, "S ", &mut p.env2_s, d.env2_s, false);
            vslider(ui, g, hover, 1210.0, "R ", &mut p.env2_r, d.env2_r, false);
        }

        // ---- CHORUS (with the extras of the separate chorus plug-in: I+II, noise, mix)
        header(ui, g, 1228.0, 146.0, "CHORUS", HDR_BLUE);
        for (i, (name, col, tip, x, y)) in [
            ("OFF", WHITE_BTN, "Chorus off", 1248.0, 130.0),
            ("I", YELLOW, "Chorus I · slow and gentle", 1280.0, 130.0),
            ("II", ORANGE, "Chorus II · faster and wider", 1248.0, 212.0),
            ("I+II", ORANGE, "Chorus I+II · fast shimmer (extra from the chorus plug-in)", 1280.0, 212.0),
        ]
        .iter()
        .enumerate()
        {
            if button(ui, g, hover, *x, *y, 24.0, *col, p.chorus == i as u8, tip).clicked() {
                p.chorus = i as u8;
            }
            label(ui, g, *x, *y + 36.0, name);
        }
        vslider(ui, g, hover, 1320.0, "NOISE", &mut p.chorus_noise, d.chorus_noise, false);
        vslider(ui, g, hover, 1352.0, "MIX", &mut p.chorus_mix, d.chorus_mix, false);

        // ---- MEMORY
        header(ui, g, 1378.0, 194.0, "MEMORY", HDR_BLUE);
        {
            let painter = ui.painter();
            let disp = g.r(1392.0, 92.0, 62.0, 40.0);
            painter.rect_filled(disp, CornerRadius::same((2.0 * g.s) as u8), Color32::from_rgb(30, 4, 4));
            painter.rect_stroke(disp, CornerRadius::same((2.0 * g.s) as u8), Stroke::new(1.0_f32, Color32::from_gray(70)), StrokeKind::Inside);
            let txt = if self.manual || self.library.is_some() { "--".to_string() } else { format!("{}{}", self.bank + 1, self.patch + 1) };
            let col = if self.write_armed && (ui.input(|i| i.time) * 4.0).fract() < 0.5 { LED_OFF } else { LED_ON };
            painter.text(disp.center(), Align2::CENTER_CENTER, txt, g.mono(28.0), col);
            label(ui, g, 1423.0, 140.0, "BANK · PATCH");
        }
        if button(ui, g, hover, 1492.0, 104.0, 28.0, ORANGE, self.manual, "MANUAL · the sound follows where every control is right now").clicked() {
            self.manual = true;
            self.library = None;
            self.write_armed = false;
        }
        label(ui, g, 1492.0, 136.0, "MANUAL");
        if button(ui, g, hover, 1538.0, 104.0, 28.0, Color32::from_rgb(200, 60, 50), self.write_armed, "WRITE · press, then pick bank + number to store the sound").clicked() {
            self.write_armed = !self.write_armed;
        }
        label(ui, g, 1538.0, 136.0, "WRITE");

        // bank row (1-7) and patch row (1-8)
        let bx0 = 1394.0;
        ui.painter().text(g.p(bx0 - 5.0, 187.0), Align2::RIGHT_CENTER, "B", g.f(9.0), DIM);
        let mut pick: Option<(Option<usize>, Option<usize>)> = None;
        for b in 0..BANKS {
            let x = bx0 + b as f32 * 24.0 + 10.0;
            if button(ui, g, hover, x, 176.0, 20.0, GREY_BTN, !self.manual && self.library.is_none() && self.bank == b, &format!("Bank {}", b + 1)).clicked() {
                pick = Some((Some(b), None));
            }
            label(ui, g, x, 207.0, &format!("{}", b + 1));
        }
        ui.painter().text(g.p(bx0 - 5.0, 253.0), Align2::RIGHT_CENTER, "P", g.f(9.0), DIM);
        for n in 0..PER_BANK {
            let x = bx0 + n as f32 * 21.5 + 9.0;
            let col = if n < 4 { WHITE_BTN } else { YELLOW };
            if button(ui, g, hover, x, 242.0, 18.0, col, !self.manual && self.library.is_none() && self.patch == n, &format!("Patch {}", n + 1)).clicked() {
                pick = Some((None, Some(n)));
            }
            label(ui, g, x, 273.0, &format!("{}", n + 1));
        }
        if let Some((b, n)) = pick {
            let bank = b.unwrap_or(self.bank);
            let patch = n.unwrap_or(self.patch);
            if self.write_armed {
                if n.is_some() {
                    self.write_to(bank, patch);
                } else {
                    self.bank = bank;
                }
            } else {
                self.select_patch(bank, patch);
            }
        }
        let name = if self.write_armed {
            "pick where to store".to_string()
        } else if let Some((_, n, _)) = &self.library {
            n.clone()
        } else if self.manual {
            "Manual".to_string()
        } else {
            self.patches[self.slot()].name.clone()
        };
        ui.painter().text(g.p(1475.0, 300.0), Align2::CENTER_CENTER, name, g.f(9.5), if self.write_armed { ACCENT } else { DIM });

        self.env_page = env_page;
        for e in events {
            self.send(e);
        }
    }

    fn draw_lower(&mut self, ui: &mut egui::Ui, g: &Geo, hover: &mut String) {
        let painter = ui.painter();
        // name strip between the panel and the keys
        let strip = g.r(24.0, 344.0, VW - 48.0, 44.0);
        painter.rect_filled(strip, CornerRadius::ZERO, Color32::from_rgb(16, 16, 18));
        painter.line_segment([strip.left_top(), strip.right_top()], Stroke::new(1.0_f32, Color32::from_gray(50)));
        painter.text(g.p(VW - 40.0, 366.0), Align2::RIGHT_CENTER, "LINUX-J60", FontId::proportional(24.0 * g.s), TEXT);
        // colour stripes, a nod to early-80s panels
        for (i, c) in [ORANGE, YELLOW, WHITE_BTN].iter().enumerate() {
            painter.rect_filled(g.r(40.0 + i as f32 * 36.0, 362.0, 30.0, 6.0), CornerRadius::ZERO, *c);
        }
        // the extras: voice mode, glide, drive, the delay section, reverb, tempo and velocity
        let p = &mut self.params;
        let gl = &mut self.global;
        let d = Params::default();
        let (r1, r2) = (356.0, 377.0);
        mini_choice(ui, g, hover, 200.0, r1, "VOICE", &["POLY", "SOLO", "UNISON"], 42.0, &mut p.assign,
            "VOICE · POLY: six notes at once · SOLO: one note, the last key wins · UNISON: all six voices on one note, slightly detuned");
        mini_slider(ui, g, hover, 376.0, r1, 60.0, "GLIDE", &mut p.glide, 0.0,
            "GLIDE · how long the pitch slides from note to note (SOLO and UNISON only)");
        mini_toggle(ui, g, hover, 444.0, r1, 42.0, "LEGATO", &mut p.legato,
            "LEGATO · in SOLO / UNISON, keys played while another is held don't restart the envelopes");
        mini_choice(ui, g, hover, 560.0, r1, "DRIVE", &["OFF", "OVERDRIVE", "DIST"], 52.0, &mut p.drive,
            "DRIVE · OVERDRIVE or DISTORTION in place of the chorus (it bites harder on high notes)");
        mini_slider(ui, g, hover, 776.0, r1, 50.0, "AMOUNT", &mut p.drive_amt, d.drive_amt, "DRIVE AMOUNT · how hard the drive is pushed");
        mini_slider(ui, g, hover, 868.0, r1, 50.0, "TONE", &mut p.drive_tone, d.drive_tone,
            "DRIVE TONE · lower is louder and brighter");
        mini_slider(ui, g, hover, 1004.0, r1, 60.0, "CONDITION", &mut p.condition, d.condition,
            "CONDITION · how much the six voices differ in tuning, filter, envelope and level (0 = identical)");
        let mut t = (gl.tempo - 40.0) / 200.0;
        mini_slider(ui, g, hover, 1118.0, r1, 70.0, "TEMPO", &mut t, 0.4,
            "TEMPO · for the synced echo and arpeggio (follows MIDI clock when a sequencer sends it)");
        gl.tempo = (40.0 + 200.0 * t.clamp(0.0, 1.0)).round();
        ui.painter().text(g.p(1194.0, r1), Align2::LEFT_CENTER, format!("{:.0} BPM", gl.tempo), g.f(8.5), DIM);
        mini_toggle(ui, g, hover, 1250.0, r1, 52.0, "ARP SYNC", &mut p.arp_sync,
            "ARP SYNC · the arpeggio follows the tempo; its RATE fader then picks 1/4, 1/8, 1/8T, 1/16, 1/16T or 1/32");
        mini_toggle(ui, g, hover, 1308.0, r1, 52.0, "LFO KEY", &mut p.lfo_key_trig,
            "LFO KEY TRIGGER · each new phrase restarts the LFO from its lowest point");
        mini_toggle(ui, g, hover, 1366.0, r1, 52.0, "HPF B", &mut p.hpf_gentle,
            "HPF TYPE B · a gentler high-pass: position 1 flat, 2 a light cut, 3 a strong cut");
        mini_slider(ui, g, hover, 200.0, r2, 60.0, "ECHO", &mut p.dly_lvl, 0.0, "DELAY SECTION · level of the echoes (or of the flanger)");
        mini_slider(ui, g, hover, 302.0, r2, 52.0, "TIME", &mut p.dly_time, d.dly_time,
            "ECHO TIME · 5 ms to 0.8 s, or 1/32 note to a whole bar with SYNC");
        mini_toggle(ui, g, hover, 360.0, r2, 36.0, "SYNC", &mut p.dly_sync, "ECHO SYNC · time as a note length at the TEMPO");
        mini_choice(ui, g, hover, 402.0, r2, "", &["ECHO", "PAN", "CH I", "CH II", "FLANGE", "ECH+CH"], 36.0, &mut p.dly_mode,
            "DELAY SECTION MODE · echo, echo bouncing right/left, chorus I, wide chorus II, flanger, or echo plus chorus");
        mini_slider(ui, g, hover, 690.0, r2, 55.0, "REVERB", &mut p.rev_lvl, 0.0, "REVERB · level");
        mini_slider(ui, g, hover, 786.0, r2, 48.0, "TIME", &mut p.rev_time, d.rev_time, "REVERB TIME · how long the room rings");
        mini_choice(ui, g, hover, 842.0, r2, "", &["AMB", "ROOM", "HALL 1", "HALL 2", "PLATE", "MOD"], 36.0, &mut p.rev_type,
            "REVERB TYPE · ambience, room, two halls, plate, or a slowly moving (modulated) space");
        mini_slider(ui, g, hover, 1140.0, r2, 45.0, "VEL VCF", &mut gl.vcf_vel, 0.41,
            "VELOCITY TO FILTER · harder playing opens the filter, softer closes it (64 is neutral)");
        mini_slider(ui, g, hover, 1236.0, r2, 45.0, "VEL VCA", &mut gl.vca_vel, 0.0,
            "VELOCITY TO LOUDNESS · harder playing is louder (0 = every note the same)");
        mini_slider(ui, g, hover, 1360.0, r2, 50.0, "VCA TONE", &mut p.vca_tone, d.vca_tone,
            "VCA TONE · below the middle more bass and level, above it more treble");
    }

    fn draw_keyboard(&mut self, ui: &mut egui::Ui, g: &Geo, hover: &mut String) {
        // ---- bender panel
        let painter = ui.painter().clone();
        let bp = g.r(24.0, 388.0, 166.0, 276.0);
        painter.rect_filled(bp, CornerRadius::ZERO, Color32::from_rgb(20, 20, 22));
        painter.line_segment([bp.right_top(), bp.right_bottom()], Stroke::new(1.0_f32, Color32::from_gray(45)));
        knob(ui, g, hover, 62.0, 424.0, 18.0, "VOLUME", &mut self.global.volume, 0.45);
        knob(ui, g, hover, 150.0, 424.0, 14.0, "TUNE", &mut self.global.tune, 0.5);

        // transpose H/M/L switch and the LFO trigger button
        {
            let mut o = self.global.octave;
            let labels = ["L", "M", "H"];
            let x = 112.0;
            painter.text(g.p(x, 404.0), Align2::CENTER_CENTER, "TRANSPOSE", g.f(8.5), TEXT);
            for i in 0..3u8 {
                let r = g.r(x - 9.0, 446.0 - i as f32 * 14.0, 18.0, 12.0);
                let resp = ui.interact(r, ui.id().with(("oct", i)), Sense::click());
                if resp.clicked() {
                    o = i;
                }
                if resp.hovered() {
                    *hover = "TRANSPOSE · whole-keyboard octave (L low, M normal, H high)".into();
                }
                let on = o == i;
                painter.rect_filled(r, CornerRadius::same((2.0 * g.s) as u8), if on { Color32::from_gray(205) } else { Color32::from_gray(10) });
                painter.rect_stroke(r, CornerRadius::same((2.0 * g.s) as u8), Stroke::new(1.0_f32, Color32::from_gray(80)), StrokeKind::Inside);
                painter.text(r.center(), Align2::CENTER_CENTER, labels[i as usize], g.f(8.0), if on { Color32::BLACK } else { DIM });
            }
            self.global.octave = o;
        }
        let trig = button(ui, g, hover, 62.0, 488.0, 34.0, ORANGE, self.lfo_trig, "LFO TRIG · hold to run the LFO (in MAN trigger mode)");
        let down = trig.is_pointer_button_down_on();
        if down != self.lfo_trig {
            self.lfo_trig = down;
            self.send(Event::LfoTrigger(down));
        }
        painter.text(g.p(62.0, 522.0), Align2::CENTER_CENTER, "LFO TRIG", g.f(8.5), TEXT);

        // bend sensitivity, small horizontal faders
        for (i, (name, val, def)) in [("DCO", 0usize, 0.15f32), ("VCF", 1, 0.0)].iter().enumerate() {
            let y = 488.0 + i as f32 * 22.0;
            let x0 = 110.0;
            let w = 64.0;
            painter.text(g.p(x0 - 6.0, y), Align2::RIGHT_CENTER, *name, g.f(8.5), TEXT);
            let r = g.r(x0, y - 7.0, w, 14.0);
            let resp = ui.interact(r, ui.id().with(("bendamt", *val)), Sense::click_and_drag());
            let v = if *val == 0 { &mut self.params.bend_dco } else { &mut self.params.bend_vcf };
            if resp.dragged() {
                *v = (*v + resp.drag_delta().x / (w * g.s)).clamp(0.0, 1.0);
            }
            if resp.double_clicked() {
                *v = *def;
            }
            if resp.hovered() {
                *hover = format!("Bender amount on the {name} · {:.1}", *v * 10.0);
            }
            painter.rect_filled(g.r(x0, y - 2.0, w, 4.0), CornerRadius::same(1), Color32::from_gray(4));
            let cx = x0 + w * *v;
            painter.rect_filled(g.r(cx - 5.0, y - 7.0, 10.0, 14.0), CornerRadius::same(2), Color32::from_gray(215));
        }

        // bender lever
        {
            let r = g.r(40.0, 560.0, 134.0, 56.0);
            painter.rect_filled(r, CornerRadius::same((4.0 * g.s) as u8), Color32::from_gray(12));
            painter.rect_stroke(r, CornerRadius::same((4.0 * g.s) as u8), Stroke::new(1.0_f32, Color32::from_gray(70)), StrokeKind::Inside);
            let resp = ui.interact(r, ui.id().with("bender"), Sense::click_and_drag());
            let mut b = self.bend;
            if resp.is_pointer_button_down_on() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    b = ((pos.x - r.center().x) / (r.width() * 0.42)).clamp(-1.0, 1.0);
                }
            } else {
                b = 0.0;
            }
            if resp.hovered() {
                *hover = "BENDER · drag sideways to bend (springs back to the centre when let go)".into();
            }
            if (b - self.bend).abs() > 1e-4 {
                self.bend = b;
                self.send(Event::Bend(b));
            }
            let cx = r.center().x + b * r.width() * 0.42;
            let lever = Rect::from_center_size(pos2(cx, r.center().y), vec2(14.0 * g.s, 44.0 * g.s));
            painter.rect_filled(lever.translate(vec2(2.0, 2.0)), CornerRadius::same(3), Color32::from_black_alpha(160));
            painter.rect_filled(lever, CornerRadius::same(3), Color32::from_gray(190));
            painter.line_segment([pos2(r.center().x, r.bottom() - 4.0 * g.s), pos2(r.center().x, r.bottom() - 10.0 * g.s)], Stroke::new(1.0_f32, DIM));
            painter.text(g.p(107.0, 628.0), Align2::CENTER_CENTER, "BENDER", g.f(8.5), TEXT);
        }

        // ---- keys
        let first: u8 = 36; // C2
        let last: u8 = 96; // C7, 61 keys
        let kx = 196.0;
        let kw_total = VW - 24.0 - kx;
        let whites: Vec<u8> = (first..=last).filter(|n| !is_black(*n)).collect();
        let ww = kw_total / whites.len() as f32;
        let ky = 392.0;
        let kh = 268.0;
        let bh = kh * 0.62;
        let bw = ww * 0.62;

        let mut lit = [false; 128];
        for n in self.sounding.iter().flatten() {
            lit[*n as usize] = true;
        }
        for n in self.pc_keys.values() {
            lit[*n as usize] = true;
        }
        if let Some(n) = self.mouse_note {
            lit[n as usize] = true;
        }

        let mut white_x = HashMap::new();
        for (i, n) in whites.iter().enumerate() {
            white_x.insert(*n, kx + i as f32 * ww);
        }
        let black_rect = |n: u8| -> Rect {
            // centred on the line between two white keys, nudged like a real keyboard
            let left_white = white_x[&(n - 1)];
            let nudge = match n % 12 { 1 => -0.12, 3 => 0.12, 6 => -0.14, 8 => 0.0, _ => 0.14 };
            let cx = left_white + ww + nudge * ww;
            g.r(cx - bw * 0.5, ky, bw, bh)
        };

        let kb_rect = g.r(kx, ky, kw_total, kh);
        painter.rect_filled(kb_rect.expand(2.0), CornerRadius::ZERO, Color32::from_gray(5));
        for n in &whites {
            let x = white_x[n];
            let r = g.r(x + 0.6, ky, ww - 1.2, kh);
            let col = if lit[*n as usize] { Color32::from_rgb(255, 196, 140) } else { Color32::from_rgb(238, 236, 228) };
            painter.rect_filled(r, CornerRadius { nw: 0, ne: 0, sw: (3.0 * g.s) as u8, se: (3.0 * g.s) as u8 }, col);
            painter.rect_filled(g.r(x + 0.6, ky + kh - 8.0, ww - 1.2, 8.0), CornerRadius { nw: 0, ne: 0, sw: (3.0 * g.s) as u8, se: (3.0 * g.s) as u8 }, Color32::from_rgb(200, 198, 190));
            if n % 12 == 0 {
                painter.text(g.p(x + ww * 0.5, ky + kh - 20.0), Align2::CENTER_CENTER, format!("C{}", n / 12 - 1), g.f(8.5), Color32::from_gray(140));
            }
        }
        for n in first..=last {
            if !is_black(n) {
                continue;
            }
            let r = black_rect(n);
            painter.rect_filled(r.translate(vec2(1.5 * g.s, 2.0 * g.s)), CornerRadius::same(2), Color32::from_black_alpha(120));
            let col = if lit[n as usize] { Color32::from_rgb(220, 110, 40) } else { Color32::from_rgb(18, 18, 20) };
            painter.rect_filled(r, CornerRadius { nw: 0, ne: 0, sw: (2.0 * g.s) as u8, se: (2.0 * g.s) as u8 }, col);
            painter.rect_filled(Rect::from_min_max(r.left_bottom() - vec2(-2.0 * g.s, 10.0 * g.s), r.right_bottom() - vec2(2.0 * g.s, 3.0 * g.s)), CornerRadius::same(1), Color32::from_white_alpha(18));
        }
        // shadow of the panel lip over the keys
        painter.rect_filled(g.r(kx, ky, kw_total, 5.0), CornerRadius::ZERO, Color32::from_black_alpha(140));

        // mouse playing
        let resp = ui.interact(kb_rect, ui.id().with("keys"), Sense::click_and_drag());
        let mut under = None;
        if resp.is_pointer_button_down_on() {
            if let Some(pos) = resp.interact_pointer_pos() {
                for n in first..=last {
                    if is_black(n) && black_rect(n).contains(pos) {
                        under = Some(n);
                        break;
                    }
                }
                if under.is_none() {
                    let i = ((pos.x - g.p(kx, 0.0).x) / (ww * g.s)).floor();
                    if i >= 0.0 && (i as usize) < whites.len() {
                        under = Some(whites[i as usize]);
                    }
                }
            }
        }
        if resp.hovered() && hover.is_empty() {
            *hover = "Click the keys to play · a MIDI keyboard or the PC keyboard work too".into();
        }
        if under != self.mouse_note {
            if let Some(n) = self.mouse_note {
                self.send(Event::NoteOff(n));
            }
            if let Some(n) = under {
                self.send(Event::NoteOn(n, UI_VELOCITY));
            }
            self.mouse_note = under;
        }
    }

    fn draw_status_bar(&mut self, ui: &mut egui::Ui, g: &Geo) {
        let painter = ui.painter();
        let bar = g.r(0.0, 664.0, VW, 36.0);
        painter.rect_filled(bar, CornerRadius::ZERO, BAR);
        painter.line_segment([bar.left_top(), bar.right_top()], Stroke::new(1.0_f32, Color32::from_gray(8)));
        let msg = match &self.message {
            Some((m, t)) if t.elapsed().as_secs() < 4 => m.clone(),
            _ => {
                if self.hover.is_empty() {
                    "Point at a control to see what it does · click the sound name to browse patches · PC keys: A W S E D F T G Y H U J K, Z / X octave".to_string()
                } else {
                    self.hover.clone()
                }
            }
        };
        painter.text(g.p(24.0, 682.0), Align2::LEFT_CENTER, msg, g.f(11.0), TEXT);

        // PC keyboard octave
        painter.text(
            g.p(VW - 330.0, 682.0),
            Align2::RIGHT_CENTER,
            format!("PC keyboard octave: {:+}", self.pc_octave),
            g.f(10.5),
            DIM,
        );
        // voice lights
        painter.text(g.p(VW - 300.0, 682.0), Align2::LEFT_CENTER, "VOICES", g.f(9.5), DIM);
        for i in 0..VOICES {
            let on = self.sounding[i].is_some();
            painter.circle_filled(g.p(VW - 250.0 + i as f32 * 14.0, 682.0), 4.0 * g.s, if on { ACCENT } else { Color32::from_gray(50) });
        }
        // level meter
        painter.text(g.p(VW - 150.0, 682.0), Align2::LEFT_CENTER, "LEVEL", g.f(9.5), DIM);
        let m = g.r(VW - 110.0, 677.0, 86.0, 10.0);
        painter.rect_filled(m, CornerRadius::same(2), Color32::from_gray(14));
        let lv = (self.level * 1.2).clamp(0.0, 1.0);
        let fill = Rect::from_min_size(m.min, vec2(m.width() * lv, m.height()));
        let col = if lv > 0.9 { Color32::from_rgb(230, 60, 50) } else { Color32::from_rgb(90, 200, 110) };
        painter.rect_filled(fill, CornerRadius::same(2), col);
    }
}
