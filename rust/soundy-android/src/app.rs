use std::ops::RangeInclusive;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, Frame, Label, Layout, Margin, RichText, Stroke,
    StrokeKind, Vec2,
};
use soundy_core::{theme, DesktopState, MixerCommand, TrackState};

use crate::net::{fmt_time, spawn_net, ConnStatus, NetEvent, NetHandle, USB_TUNNEL_URL};

const fn c32(rgb: theme::Rgb) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

const BG: Color32 = c32(theme::BG);
const TOPBAR: Color32 = c32(theme::TOPBAR);
const PANEL: Color32 = c32(theme::PANEL);
const PANEL2: Color32 = c32(theme::PANEL2);
const INPUT_BG: Color32 = c32(theme::INPUT_BG);
const BTN_BG: Color32 = c32(theme::BTN_BG);
const BTN_HOVER: Color32 = c32(theme::BTN_HOVER);
const BTN_ACTIVE: Color32 = c32(theme::BTN_ACTIVE);
const LINE: Color32 = c32(theme::LINE);
const LINE2: Color32 = c32(theme::LINE2);
const LINE_HOVER: Color32 = c32(theme::LINE_HOVER);
const TEXT: Color32 = c32(theme::TEXT);
const DIM: Color32 = c32(theme::DIM);
const DIM2: Color32 = c32(theme::DIM2);
const AMBER: Color32 = c32(theme::AMBER);
const AMBER_DARK: Color32 = c32(theme::AMBER_DARK);
const AMBER_CHIP_BG: Color32 = c32(theme::AMBER_CHIP_BG);
const AMBER_CHIP_BORDER: Color32 = c32(theme::AMBER_CHIP_BORDER);
const RED: Color32 = c32(theme::RED);
const RED_SOFT: Color32 = c32(theme::RED_SOFT);
const RED_BG_DEEP: Color32 = c32(theme::RED_BG_DEEP);
const RED_BORDER_STRONG: Color32 = c32(theme::RED_BORDER_STRONG);
const GREEN: Color32 = c32(theme::GREEN);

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
    conn_expanded: bool,
}

impl MixerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_style(&cc.egui_ctx);
        let (net, events) = spawn_net(cc.egui_ctx.clone());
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
            conn_expanded: true,
        }
    }

    fn drain(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                NetEvent::Status(status) => {
                    if let ConnStatus::Connected(url) = &status {
                        self.server_input = url.clone();
                        self.toast = None;
                        self.conn_expanded = false;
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

    fn stop_all(&mut self) {
        let Some(state) = &mut self.state else {
            return;
        };
        let iids: Vec<u64> = state.tracks.iter().map(|t| t.iid).collect();
        state.tracks.clear();
        for iid in iids {
            self.net.send(MixerCommand::Stop { iid });
        }
    }

    fn interpolated_pos(&self, track: &TrackState) -> f32 {
        let elapsed = self
            .last_seen
            .map(|at| at.elapsed().as_secs_f32())
            .unwrap_or(0.0);
        let pos = track.pos.max(0.0) + elapsed;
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
        let (dot, label) = match &self.status {
            ConnStatus::Connected(_) => (GREEN, "LIVE"),
            ConnStatus::Connecting(_) => (AMBER, "CONNECTING"),
            ConnStatus::Looking => (AMBER, "SCANNING"),
            ConnStatus::Disconnected => (DIM, "OFFLINE"),
            ConnStatus::Error(_) => (RED, "RETRYING"),
        };

        Frame::new()
            .fill(TOPBAR)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    brand_logo(ui);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add(Label::new(
                            RichText::new("SOUNDY").strong().size(16.0).color(TEXT),
                        ));
                        ui.add(Label::new(
                            RichText::new("MIXER").size(9.5).strong().color(AMBER),
                        ));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        status_pill(ui, dot, label);
                    });
                });
            });
    }

    fn connection_panel(&mut self, ui: &mut egui::Ui) {
        let is_connected = matches!(self.status, ConnStatus::Connected(_));
        let expanded = !is_connected || self.conn_expanded;

        Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if is_connected {
                            let toggle_lbl = if expanded { "Hide" } else { "Connection" };
                            if ui.add(small_button(toggle_lbl)).clicked() {
                                self.conn_expanded = !self.conn_expanded;
                            }
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            if let ConnStatus::Connected(url) = &self.status {
                                let via = if url == USB_TUNNEL_URL { "USB" } else { "Wi-Fi" };
                                ui.add(
                                    Label::new(
                                        RichText::new(format!(
                                            "{via}: {}  (Mixers: {})",
                                            url.trim_start_matches("http://"),
                                            self.mixers
                                        ))
                                        .size(11.5)
                                        .color(DIM),
                                    )
                                    .truncate(),
                                );
                            } else {
                                ui.add(
                                    Label::new(
                                        RichText::new("LAPTOP CONNECTION")
                                            .size(10.5)
                                            .strong()
                                            .color(DIM),
                                    )
                                    .truncate(),
                                );
                            }
                        });
                    });
                });

                if !expanded {
                    return;
                }

                ui.add_space(8.0);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.server_input)
                        .hint_text("192.168.1.10:4400")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(8.0);
                let mut enter_connect =
                    response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

                ui.horizontal_wrapped(|ui| {
                    if ui.add(primary_button("Connect")).clicked() {
                        enter_connect = true;
                    }
                    if ui.add(secondary_button("Find on Wi-Fi")).clicked() {
                        self.net.discover();
                        self.status = ConnStatus::Looking;
                    }
                    if ui.add(secondary_button("USB")).clicked() {
                        self.server_input = USB_TUNNEL_URL.to_string();
                        self.net.connect_usb();
                    }
                    if matches!(
                        self.status,
                        ConnStatus::Connected(_) | ConnStatus::Connecting(_)
                    ) && ui.add(secondary_button("Disconnect")).clicked()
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

                ui.add_space(6.0);
                let detail = match &self.status {
                    ConnStatus::Connected(url) => {
                        let via = if url == USB_TUNNEL_URL { " via USB" } else { "" };
                        format!(
                            "Connected{via} to {url} (Mixers: {}, Desktops: {})",
                            self.mixers, self.desktops
                        )
                    }
                    ConnStatus::Connecting(url) => format!("Connecting to {url}..."),
                    ConnStatus::Looking => {
                        "Checking USB tunnel and broadcasting Wi-Fi probe (UDP 4401-4410)..."
                            .to_string()
                    }
                    ConnStatus::Disconnected => {
                        "Not connected. Tap Find on Wi-Fi, USB (with cable), or enter the Pair phone address."
                            .to_string()
                    }
                    ConnStatus::Error(msg) => msg.clone(),
                };
                let detail_color = if matches!(self.status, ConnStatus::Error(_)) {
                    RED_SOFT
                } else {
                    DIM
                };
                ui.add(Label::new(RichText::new(detail).size(11.5).color(detail_color)).wrap());

                if let ConnStatus::Error(_) = self.status {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(small_button("Try again")).clicked() {
                            let url = self.server_input.trim().to_string();
                            if !url.is_empty() {
                                self.net.connect(url);
                            } else {
                                self.net.discover();
                                self.status = ConnStatus::Looking;
                            }
                        }
                        if ui.add(small_button("Find on Wi-Fi")).clicked() {
                            self.net.discover();
                            self.status = ConnStatus::Looking;
                        }
                        if ui.add(small_button("Connect via USB")).clicked() {
                            self.server_input = USB_TUNNEL_URL.to_string();
                            self.net.connect_usb();
                        }
                    });
                }
            });
    }

    fn master_panel(&mut self, ui: &mut egui::Ui, state: &DesktopState) {
        Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let mut master = state.master.clamp(0.0, 1.0);
                split_header_row(
                    ui,
                    RichText::new("MASTER VOLUME").size(11.5).strong().color(DIM),
                    |ui| {
                        ui.label(
                            RichText::new(format!("{}%", (master * 100.0).round() as i32))
                                .size(16.0)
                                .strong()
                                .color(AMBER),
                        );
                    },
                );
                ui.add_space(8.0);
                let resp = big_fader(
                    ui,
                    &mut master,
                    0.0..=1.0,
                    None,
                    AMBER,
                    54.0,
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
                if track.muted { AMBER_CHIP_BORDER } else { LINE },
            ))
            .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());

                // Header row: right-side badge laid out first so title truncates without colliding.
                let scene_label = track.scene.clone().unwrap_or_else(|| "Library".to_string());
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let max_badge = (ui.available_width() * 0.42).clamp(64.0, 140.0);
                        ui.scope(|ui| {
                            ui.set_max_width(max_badge);
                            amber_chip(ui, &scene_label);
                        });
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(
                                Label::new(
                                    RichText::new(&track.name).size(15.0).strong().color(TEXT),
                                )
                                .truncate(),
                            );
                        });
                    });
                });

                ui.add_space(6.0);
                let ratio = if track.duration > 0.0 {
                    (pos / track.duration).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let (bar, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 6.0),
                    egui::Sense::hover(),
                );
                ui.painter().rect_filled(bar, CornerRadius::same(3), INPUT_BG);
                if ratio > 0.0 {
                    let mut fill = bar;
                    fill.set_width((bar.width() * ratio).max(3.0));
                    ui.painter().rect_filled(fill, CornerRadius::same(3), AMBER);
                }

                ui.add_space(4.0);
                split_header_row(
                    ui,
                    RichText::new(format!("{} / {}", fmt_time(pos), fmt_time(track.duration)))
                        .size(11.0)
                        .color(DIM),
                    |ui| {
                        ui.label(
                            RichText::new(if track.looping { "LOOP" } else { "ONE-SHOT" })
                                .size(10.5)
                                .strong()
                                .color(if track.looping { AMBER } else { DIM2 }),
                        );
                    },
                );

                ui.add_space(8.0);
                let mut gain = track.gain.clamp(0.0, theme::TRACK_GAIN_MAX);
                split_header_row(
                    ui,
                    RichText::new("VOLUME").size(10.5).strong().color(DIM),
                    |ui| {
                        let pct_text = if track.muted {
                            format!("MUTED ({}%)", (gain * 100.0).round() as i32)
                        } else {
                            format!("{}%", (gain * 100.0).round() as i32)
                        };
                        ui.label(
                            RichText::new(pct_text)
                                .size(14.0)
                                .strong()
                                .color(if track.muted { AMBER } else { TEXT }),
                        );
                    },
                );
                ui.add_space(6.0);
                let slider_fill = if track.muted { AMBER_CHIP_BORDER } else { AMBER };
                let slider = big_fader(
                    ui,
                    &mut gain,
                    0.0..=theme::TRACK_GAIN_MAX,
                    Some(1.0),
                    slider_fill,
                    52.0,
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

                ui.add_space(8.0);
                let btn_gap = 8.0;
                let btn_w = ((ui.available_width() - btn_gap) * 0.5).max(80.0);
                ui.horizontal(|ui| {
                    let mute_btn = if track.muted {
                        Button::new(RichText::new("UNMUTE").size(13.0).strong().color(AMBER_DARK))
                            .fill(AMBER)
                            .stroke(Stroke::NONE)
                    } else {
                        Button::new(RichText::new("MUTE").size(13.0).strong().color(TEXT))
                            .fill(BTN_BG)
                            .stroke(Stroke::new(1.0, LINE2))
                    }
                    .min_size(Vec2::new(btn_w, 42.0));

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

                    let stop = Button::new(RichText::new("STOP").size(13.0).strong().color(RED_SOFT))
                        .fill(RED_BG_DEEP)
                        .stroke(Stroke::new(1.0, RED_BORDER_STRONG))
                        .min_size(Vec2::new(btn_w, 42.0));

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
            .frame(Frame::new().fill(BG).inner_margin(Margin::symmetric(12, 18)))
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
                                    .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                                    .inner_margin(Margin::same(12))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        let has_tracks = !state.tracks.is_empty();
                                        let track_count = state.tracks.len();
                                        let mut stop_all_clicked = false;
                                        ui.horizontal(|ui| {
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if has_tracks {
                                                        let stop_all = Button::new(
                                                            RichText::new("STOP ALL")
                                                                .size(10.5)
                                                                .strong()
                                                                .color(RED_SOFT),
                                                        )
                                                        .fill(RED_BG_DEEP)
                                                        .stroke(Stroke::new(
                                                            1.0,
                                                            RED_BORDER_STRONG,
                                                        ))
                                                        .min_size(Vec2::new(0.0, 28.0));
                                                        if ui.add(stop_all).clicked() {
                                                            stop_all_clicked = true;
                                                        }
                                                    }
                                                    ui.label(
                                                        RichText::new(format!("{track_count} live"))
                                                            .size(11.0)
                                                            .strong()
                                                            .color(AMBER),
                                                    );
                                                    ui.with_layout(
                                                        Layout::left_to_right(Align::Center),
                                                        |ui| {
                                                            ui.add(
                                                                Label::new(
                                                                    RichText::new("NOW PLAYING")
                                                                        .size(11.0)
                                                                        .strong()
                                                                        .color(DIM),
                                                                )
                                                                .truncate(),
                                                            );
                                                        },
                                                    );
                                                },
                                            );
                                        });
                                        if stop_all_clicked {
                                            self.stop_all();
                                        }
                                        ui.add_space(6.0);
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
                                                    "Scene: {}  •  {}  •  {} sounds",
                                                    state.scene.label,
                                                    next_label,
                                                    state.library_count
                                                ))
                                                .size(11.5)
                                                .color(DIM),
                                            )
                                            .wrap(),
                                        );
                                    });
                                ui.add_space(10.0);

                                if state.tracks.is_empty() {
                                    empty_box(
                                        ui,
                                        "Nothing playing.",
                                        "Trigger a sound on the laptop and it will appear here with its own fader.",
                                    );
                                } else {
                                    for track in &state.tracks {
                                        self.track_card(ui, track);
                                        ui.add_space(8.0);
                                    }
                                }
                            }
                            None => {
                                empty_box(
                                    ui,
                                    "Waiting for the desktop",
                                    "Connect to the same Wi-Fi (or plug in a USB cable with USB Phone enabled on the laptop). Soundy finds it automatically, or tap USB / enter the Pair phone address.",
                                );
                            }
                        }

                        if let Some((msg, at)) = &self.toast {
                            if at.elapsed() < Duration::from_secs(4) {
                                ui.add_space(10.0);
                                Frame::new()
                                    .fill(RED_BG_DEEP)
                                    .stroke(Stroke::new(1.0, RED_BORDER_STRONG))
                                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                                    .inner_margin(Margin::symmetric(12, 8))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.add(
                                            Label::new(RichText::new(msg).size(11.5).color(RED_SOFT))
                                                .wrap(),
                                        );
                                    });
                            }
                        }
                        ui.add_space(28.0);
                    });
            });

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

/// Touch-friendly big fader widget with thick pill track, optional 100% unity marker,
/// and clamped thumb so handle never overflows outside the widget edges.
fn big_fader(
    ui: &mut egui::Ui,
    value: &mut f32,
    range: RangeInclusive<f32>,
    unity_mark: Option<f32>,
    accent: Color32,
    height: f32,
) -> egui::Response {
    let min = *range.start();
    let max = *range.end();
    let span = (max - min).max(f32::EPSILON);
    let width = ui.available_width().max(120.0);
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::click_and_drag());
    let thumb_w = 32.0f32;
    let thumb_h = (height - 10.0).clamp(26.0, 42.0);
    let track_h = 22.0f32;
    let usable_w = (rect.width() - thumb_w).max(1.0);
    let min_x = rect.left() + thumb_w * 0.5;

    if response.dragged() || response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let norm = ((pos.x - min_x) / usable_w).clamp(0.0, 1.0);
            let next = (min + norm * span).clamp(min, max);
            if (*value - next).abs() > 0.001 {
                *value = next;
                response.mark_changed();
            }
        }
    }

    let norm = ((*value - min) / span).clamp(0.0, 1.0);
    let thumb_cx = min_x + norm * usable_w;
    let track_rect = egui::Rect::from_center_size(
        rect.center(),
        Vec2::new(rect.width(), track_h),
    );
    let painter = ui.painter().with_clip_rect(rect);

    painter.rect_filled(track_rect, CornerRadius::same(11), INPUT_BG);
    painter.rect_stroke(
        track_rect,
        CornerRadius::same(11),
        Stroke::new(1.0, LINE),
        StrokeKind::Inside,
    );

    if let Some(unity) = unity_mark {
        let u_norm = ((unity - min) / span).clamp(0.0, 1.0);
        let ux = min_x + u_norm * usable_w;
        painter.line_segment(
            [
                egui::pos2(ux, track_rect.top() + 3.0),
                egui::pos2(ux, track_rect.bottom() - 3.0),
            ],
            Stroke::new(1.5, LINE2),
        );
    }

    let fill_w = (thumb_cx - track_rect.left()).clamp(0.0, track_rect.width());
    if fill_w > 1.0 {
        let fill_rect = egui::Rect::from_min_size(
            track_rect.min,
            Vec2::new(fill_w.max(10.0).min(track_rect.width()), track_rect.height()),
        );
        painter.rect_filled(fill_rect, CornerRadius::same(11), accent);
    }

    let active = response.dragged() || response.is_pointer_button_down_on();
    let thumb_rect = egui::Rect::from_center_size(
        egui::pos2(thumb_cx, rect.center().y),
        Vec2::new(thumb_w, thumb_h),
    );
    painter.rect_filled(
        thumb_rect,
        CornerRadius::same(9),
        if active { BTN_HOVER } else { BTN_ACTIVE },
    );
    painter.rect_stroke(
        thumb_rect,
        CornerRadius::same(9),
        Stroke::new(if active { 1.8 } else { 1.2 }, if active { AMBER } else { LINE_HOVER }),
        StrokeKind::Inside,
    );
    let grip_x = thumb_rect.center().x;
    let grip_top = thumb_rect.center().y - 7.0;
    let grip_bot = thumb_rect.center().y + 7.0;
    for offset in [-3.5, 3.5] {
        painter.line_segment(
            [
                egui::pos2(grip_x + offset, grip_top),
                egui::pos2(grip_x + offset, grip_bot),
            ],
            Stroke::new(1.2, DIM2),
        );
    }

    response
}

fn split_header_row(
    ui: &mut egui::Ui,
    left: RichText,
    right: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            right(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(Label::new(left).truncate());
            });
        });
    });
}

fn empty_box(ui: &mut egui::Ui, title: &str, body: &str) {
    Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add(Label::new(RichText::new(title).size(15.0).strong().color(TEXT)).wrap());
                ui.add_space(6.0);
                ui.add(Label::new(RichText::new(body).size(12.0).color(DIM)).wrap());
            });
        });
}

fn brand_logo(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(8), AMBER);
    let bars = [
        (7.0, 10.0, 3.0, 8.0),
        (12.5, 6.0, 3.0, 16.0),
        (18.0, 12.0, 3.0, 6.0),
    ];
    for (x, y, w, h) in bars {
        painter.rect_filled(
            egui::Rect::from_min_size(rect.min + Vec2::new(x, y), Vec2::new(w, h)),
            CornerRadius::same(1),
            AMBER_DARK,
        );
    }
}

fn status_pill(ui: &mut egui::Ui, dot_color: Color32, text: &str) {
    Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
        .inner_margin(Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 3.5, dot_color);
                ui.add(Label::new(RichText::new(text).size(11.0).strong().color(dot_color)));
            });
        });
}

fn amber_chip(ui: &mut egui::Ui, text: &str) {
    let max_w = ui.available_width().max(24.0);
    Frame::new()
        .fill(AMBER_CHIP_BG)
        .stroke(Stroke::new(1.0, AMBER_CHIP_BORDER))
        .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.set_max_width((max_w - 18.0).max(20.0));
            ui.add(Label::new(RichText::new(text).size(10.0).strong().color(AMBER)).truncate());
        });
}

fn primary_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_string()).size(12.5).strong().color(AMBER_DARK))
        .fill(AMBER)
        .stroke(Stroke::NONE)
        .min_size(Vec2::new(0.0, 36.0))
}

fn secondary_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_string()).size(12.5).color(TEXT))
        .fill(BTN_BG)
        .stroke(Stroke::new(1.0, LINE2))
        .min_size(Vec2::new(0.0, 36.0))
}

fn small_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_string()).size(11.0).color(TEXT))
        .fill(BTN_BG)
        .stroke(Stroke::new(1.0, LINE2))
        .min_size(Vec2::new(0.0, 28.0))
}

fn configure_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.window_stroke = Stroke::new(1.0, LINE2);
    visuals.window_corner_radius = CornerRadius::same(theme::RADIUS_PANEL);
    visuals.extreme_bg_color = INPUT_BG;
    visuals.faint_bg_color = PANEL2;
    visuals.error_fg_color = RED;
    visuals.warn_fg_color = AMBER;
    visuals.hyperlink_color = AMBER;
    visuals.selection.bg_fill = c32(theme::AMBER_SELECTION);
    visuals.selection.stroke = Stroke::new(1.0, AMBER);

    let radius = CornerRadius::same(theme::RADIUS_CONTROL);
    visuals.widgets.noninteractive.bg_fill = PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.noninteractive.corner_radius = radius;

    visuals.widgets.inactive.bg_fill = BTN_BG;
    visuals.widgets.inactive.weak_bg_fill = BTN_BG;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, LINE2);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.inactive.corner_radius = radius;

    visuals.widgets.hovered.bg_fill = BTN_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BTN_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, LINE_HOVER);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.hovered.corner_radius = radius;

    visuals.widgets.active.bg_fill = BTN_ACTIVE;
    visuals.widgets.active.weak_bg_fill = BTN_ACTIVE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, AMBER);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.active.corner_radius = radius;

    ctx.set_visuals(visuals);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(12.0, 8.0);
        style.spacing.interact_size.y = 24.0;
    });
}
