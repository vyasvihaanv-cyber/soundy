use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, Frame, Label, Layout, Margin, RichText, Stroke,
    Vec2,
};
use soundy_core::{DesktopState, MixerCommand, TrackState};

use crate::net::{fmt_time, spawn_net, ConnStatus, NetEvent, NetHandle};

const BG: Color32 = Color32::from_rgb(0x0b, 0x0d, 0x10);
const PANEL: Color32 = Color32::from_rgb(0x12, 0x15, 0x19);
const PANEL2: Color32 = Color32::from_rgb(0x18, 0x1c, 0x22);
const LINE: Color32 = Color32::from_rgb(0x24, 0x2b, 0x34);
const TEXT: Color32 = Color32::from_rgb(0xe9, 0xed, 0xf2);
const DIM: Color32 = Color32::from_rgb(0x8a, 0x94, 0xa2);
const AMBER: Color32 = Color32::from_rgb(0xff, 0xb4, 0x54);
const RED: Color32 = Color32::from_rgb(0xff, 0x55, 0x66);
const GREEN: Color32 = Color32::from_rgb(0x5e, 0xe3, 0x9a);

pub struct MixerApp {
    net: NetHandle,
    events: std::sync::mpsc::Receiver<NetEvent>,
    server_input: String,
    status: ConnStatus,
    state: Option<DesktopState>,
    mixers: usize,
    desktops: usize,
    last_seen: Option<Instant>,
    toast: Option<(String, Instant)>,
}

impl MixerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_style(&cc.egui_ctx);
        let (net, events) = spawn_net(cc.egui_ctx.clone());
        // Try auto-discovery on launch (like the legacy Android app).
        net.discover();
        Self {
            net,
            events,
            server_input: String::new(),
            status: ConnStatus::Looking,
            state: None,
            mixers: 0,
            desktops: 0,
            last_seen: None,
            toast: None,
        }
    }

    fn drain(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                NetEvent::Status(status) => {
                    if let ConnStatus::Connected(url) = &status {
                        self.server_input = url.clone();
                        self.toast = None;
                    }
                    self.status = status;
                }
                NetEvent::State(state) => {
                    self.state = state;
                    self.last_seen = Some(Instant::now());
                }
                NetEvent::Clients { mixers, desktops } => {
                    self.mixers = mixers;
                    self.desktops = desktops;
                }
                NetEvent::Discovered(url) => {
                    self.server_input = url.clone();
                    self.net.connect(url);
                }
                NetEvent::Toast(msg) => {
                    self.toast = Some((msg, Instant::now()));
                }
            }
        }
    }

    fn send(&self, cmd: MixerCommand) {
        self.net.send(cmd);
    }

    fn interpolated_pos(&self, track: &TrackState) -> f32 {
        let elapsed = self
            .last_seen
            .map(|at| at.elapsed().as_secs_f32())
            .unwrap_or(0.0);
        let pos = (track.pos.max(0.0)) + elapsed;
        if track.duration > 0.0 {
            if track.looping {
                pos % track.duration
            } else {
                pos.min(track.duration)
            }
        } else {
            pos
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("SOUNDY").strong().size(20.0).color(TEXT));
            ui.label(RichText::new("MIXER").size(12.0).color(AMBER));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (dot, label) = match &self.status {
                    ConnStatus::Connected(_) => (GREEN, "LIVE".to_string()),
                    ConnStatus::Connecting(_) => (AMBER, "CONNECTING".to_string()),
                    ConnStatus::Looking => (AMBER, "SCANNING".to_string()),
                    ConnStatus::Disconnected => (DIM, "OFFLINE".to_string()),
                    ConnStatus::Error(_) => (RED, "RETRYING".to_string()),
                };
                ui.label(RichText::new(label).size(12.0).strong().color(dot));
                let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, dot);
            });
        });
    }

    fn connection_panel(&mut self, ui: &mut egui::Ui) {
        Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new("Laptop connection").size(12.0).color(DIM));
                ui.add_space(6.0);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.server_input)
                        .hint_text("192.168.1.10:4400")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                let mut enter_connect =
                    response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal_wrapped(|ui| {
                    let connect_btn = Button::new(
                        RichText::new("Connect")
                            .color(Color32::from_rgb(0x24, 0x16, 0x07))
                            .strong(),
                    )
                    .fill(AMBER);
                    if ui.add(connect_btn).clicked() {
                        enter_connect = true;
                    }
                    if ui.add(Button::new("Find on Wi-Fi")).clicked() {
                        self.net.discover();
                        self.status = ConnStatus::Looking;
                    }
                    if matches!(
                        self.status,
                        ConnStatus::Connected(_) | ConnStatus::Connecting(_)
                    ) && ui.add(Button::new("Disconnect")).clicked()
                    {
                        self.net.disconnect();
                    }
                });
                if enter_connect {
                    let url = self.server_input.trim().to_string();
                    if !url.is_empty() {
                        self.net.connect(url);
                    } else {
                        self.toast = Some((
                            "Enter the server address from Pair phone".into(),
                            Instant::now(),
                        ));
                    }
                }
                ui.add_space(4.0);
                let detail = match &self.status {
                    ConnStatus::Connected(url) => format!(
                        "Connected to {url}  (Mixers: {}  Desktops: {})",
                        self.mixers, self.desktops
                    ),
                    ConnStatus::Connecting(url) => format!("Connecting to {url}..."),
                    ConnStatus::Looking => {
                        "Broadcasting a discovery probe on local Wi-Fi (UDP 4401-4410)..."
                            .to_string()
                    }
                    ConnStatus::Disconnected => {
                        "Not connected. Tap Find on Wi-Fi or enter the address from Pair phone."
                            .to_string()
                    }
                    ConnStatus::Error(msg) => msg.clone(),
                };
                let detail_color = if matches!(self.status, ConnStatus::Error(_)) {
                    RED
                } else {
                    DIM
                };
                ui.add(Label::new(RichText::new(detail).size(11.5).color(detail_color)).wrap());
                if let ConnStatus::Error(_) = self.status {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Try again").clicked() {
                            let url = self.server_input.trim().to_string();
                            if !url.is_empty() {
                                self.net.connect(url);
                            } else {
                                self.net.discover();
                                self.status = ConnStatus::Looking;
                            }
                        }
                        if ui.button("Find laptop on Wi-Fi").clicked() {
                            self.net.discover();
                            self.status = ConnStatus::Looking;
                        }
                    });
                }
            });
    }

    fn master_panel(&mut self, ui: &mut egui::Ui, state: &DesktopState) {
        Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("MASTER").size(11.0).strong().color(DIM));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{}%", (state.master * 100.0).round() as i32))
                                .strong()
                                .color(TEXT),
                        );
                    });
                });
                let mut master = state.master.clamp(0.0, 1.0);
                let resp = ui.add(
                    egui::Slider::new(&mut master, 0.0..=1.0)
                        .show_value(false)
                        .trailing_fill(true),
                );
                if resp.changed() {
                    self.send(MixerCommand::Master { value: master });
                    if let Some(s) = &mut self.state {
                        s.master = master;
                    }
                }
            });
    }

    fn track_card(&mut self, ui: &mut egui::Ui, track: &TrackState) {
        let pos = self.interpolated_pos(track);
        Frame::new()
            .fill(PANEL2)
            .stroke(Stroke::new(
                1.0,
                if track.muted {
                    Color32::from_rgb(0x4a, 0x37, 0x1f)
                } else {
                    LINE
                },
            ))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.add(
                        Label::new(RichText::new(&track.name).size(14.5).strong().color(TEXT))
                            .truncate(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let scene = track.scene.clone().unwrap_or_else(|| "No scene".to_string());
                        ui.label(RichText::new(scene).size(10.5).color(DIM));
                    });
                });
                ui.add_space(4.0);
                let ratio = if track.duration > 0.0 {
                    (pos / track.duration).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let (bar, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), egui::Sense::hover());
                ui.painter().rect_filled(
                    bar,
                    CornerRadius::same(3),
                    Color32::from_rgb(0x0d, 0x10, 0x14),
                );
                if ratio > 0.0 {
                    let mut fill = bar;
                    fill.set_width((bar.width() * ratio).max(2.0));
                    ui.painter()
                        .rect_filled(fill, CornerRadius::same(3), AMBER);
                }
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{} / {}", fmt_time(pos), fmt_time(track.duration)))
                            .size(10.5)
                            .color(DIM),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(if track.looping { "LOOP" } else { "ONE-SHOT" })
                                .size(10.0)
                                .color(if track.looping { AMBER } else { DIM }),
                        );
                    });
                });
                ui.add_space(6.0);
                let mut gain = track.gain.clamp(0.0, 1.5);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("VOL").size(10.0).color(DIM));
                    let slider = ui.add(
                        egui::Slider::new(&mut gain, 0.0..=1.5)
                            .show_value(false)
                            .trailing_fill(true),
                    );
                    if slider.changed() {
                        self.send(MixerCommand::Gain {
                            iid: track.iid,
                            value: gain,
                        });
                        if let Some(state) = &mut self.state {
                            if let Some(t) = state.tracks.iter_mut().find(|t| t.iid == track.iid) {
                                t.gain = gain;
                            }
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(if track.muted {
                                "MUTED".to_string()
                            } else {
                                format!("{}%", (gain * 100.0).round() as i32)
                            })
                            .size(11.0)
                            .color(if track.muted { AMBER } else { TEXT }),
                        );
                    });
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let mute_btn = if track.muted {
                        Button::new(
                            RichText::new("UNMUTE")
                                .color(Color32::from_rgb(0x24, 0x16, 0x07))
                                .strong(),
                        )
                        .fill(AMBER)
                    } else {
                        Button::new("MUTE")
                    };
                    if ui.add(mute_btn).clicked() {
                        self.send(MixerCommand::Mute {
                            iid: track.iid,
                            value: !track.muted,
                        });
                        if let Some(state) = &mut self.state {
                            if let Some(t) = state.tracks.iter_mut().find(|t| t.iid == track.iid) {
                                t.muted = !track.muted;
                            }
                        }
                    }
                    let stop = Button::new(
                        RichText::new("STOP")
                            .color(Color32::from_rgb(0xff, 0xb3, 0xbb))
                            .strong(),
                    )
                    .fill(Color32::from_rgb(0x2a, 0x15, 0x19))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(0x66, 0x2e, 0x37)));
                    if ui.add(stop).clicked() {
                        self.send(MixerCommand::Stop { iid: track.iid });
                        if let Some(state) = &mut self.state {
                            state.tracks.retain(|t| t.iid != track.iid);
                        }
                    }
                });
            });
    }
}

impl eframe::App for MixerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drain();
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(Margin::same(12)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.top_bar(ui);
                        ui.add_space(10.0);
                        self.connection_panel(ui);
                        ui.add_space(10.0);

                        let state = self.state.clone();
                        match state {
                            Some(state) => {
                                self.master_panel(ui, &state);
                                ui.add_space(10.0);
                                Frame::new()
                                    .fill(PANEL)
                                    .stroke(Stroke::new(1.0, LINE))
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(Margin::same(12))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new("NOW PLAYING")
                                                    .size(11.0)
                                                    .strong()
                                                    .color(DIM),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{} live",
                                                            state.tracks.len()
                                                        ))
                                                        .size(11.0)
                                                        .color(AMBER),
                                                    );
                                                },
                                            );
                                        });
                                        ui.add_space(4.0);
                                        let next_label = match &state.next_scene {
                                            Some(next) => format!("NEXT: {}", next.label),
                                            None if state.scene.total > 0 => {
                                                "END OF SCENES".to_string()
                                            }
                                            None => "NO SCENES".to_string(),
                                        };
                                        ui.add(
                                            Label::new(
                                                RichText::new(format!(
                                                    "Scene: {}   |   {}   |   {} sounds",
                                                    state.scene.label,
                                                    next_label,
                                                    state.library_count
                                                ))
                                                .size(11.0)
                                                .color(DIM),
                                            )
                                            .wrap(),
                                        );
                                    });
                                ui.add_space(10.0);
                                if state.tracks.is_empty() {
                                    Frame::new()
                                        .fill(PANEL)
                                        .stroke(Stroke::new(1.0, LINE))
                                        .corner_radius(CornerRadius::same(12))
                                        .inner_margin(Margin::same(18))
                                        .show(ui, |ui| {
                                            ui.set_min_width(ui.available_width());
                                            ui.vertical_centered(|ui| {
                                                ui.label(
                                                    RichText::new("Nothing playing.")
                                                        .size(14.0)
                                                        .color(TEXT),
                                                );
                                                ui.add_space(4.0);
                                                ui.add(
                                                    Label::new(
                                                        RichText::new(
                                                            "Trigger a sound on the laptop and it will appear here with its own fader.",
                                                        )
                                                        .size(11.5)
                                                        .color(DIM),
                                                    )
                                                    .wrap(),
                                                );
                                            });
                                        });
                                } else {
                                    for track in &state.tracks {
                                        self.track_card(ui, track);
                                        ui.add_space(8.0);
                                    }
                                }
                            }
                            None => {
                                Frame::new()
                                    .fill(PANEL)
                                    .stroke(Stroke::new(1.0, LINE))
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(Margin::same(18))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.vertical_centered(|ui| {
                                            ui.label(
                                                RichText::new("Waiting for the desktop")
                                                    .size(15.0)
                                                    .strong()
                                                    .color(TEXT),
                                            );
                                            ui.add_space(6.0);
                                            ui.add(
                                                Label::new(
                                                    RichText::new(
                                                        "Connect to the same Wi-Fi as the laptop running Soundy. The app will find it automatically, or you can enter the address shown in Pair phone.",
                                                    )
                                                    .size(12.0)
                                                    .color(DIM),
                                                )
                                                .wrap(),
                                            );
                                        });
                                    });
                            }
                        }

                        if let Some((msg, at)) = &self.toast {
                            if at.elapsed() < Duration::from_secs(4) {
                                ui.add_space(10.0);
                                ui.add(
                                    Label::new(RichText::new(msg).size(11.0).color(RED)).wrap(),
                                );
                            }
                        }
                        ui.add_space(18.0);
                    });
            });
        // Keep playhead interpolation smooth when tracks are active; sleep longer otherwise.
        let refresh_ms = if self
            .state
            .as_ref()
            .map(|s| !s.tracks.is_empty())
            .unwrap_or(false)
        {
            100
        } else {
            500
        };
        ctx.request_repaint_after(Duration::from_millis(refresh_ms));
    }
}

fn configure_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = Color32::from_rgb(0x0d, 0x10, 0x14);
    visuals.faint_bg_color = PANEL2;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(0x1a, 0x1f, 0x26);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x1a, 0x1f, 0x26);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, LINE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x22, 0x28, 0x33);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x22, 0x28, 0x33);
    visuals.widgets.active.bg_fill = Color32::from_rgb(0x2a, 0x31, 0x3d);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(0x2a, 0x31, 0x3d);
    visuals.selection.bg_fill = Color32::from_rgb(0x5a, 0x3f, 0x1c);
    ctx.set_visuals(visuals);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(12.0, 8.0);
        style.spacing.interact_size.y = 38.0;
    });
}
