use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, Frame, Grid, Label, Layout, Margin, RichText,
    ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Vec2,
};
use soundy_core::bt_proto::BtDeviceInfo;
use soundy_core::midi_proto::MidiStatusSummary;
use soundy_core::{
    icons, is_newer_version, theme, DesktopState, InfoResponse, MixerCommand, MixerPermission,
    PadCategory, Scene, ThemeConfig, ThemePalette, ThemePreset, Track, TrackConfig, TrackState,
    UpdateCheck,
};

use crate::net::{fmt_time, spawn_net, ConnStatus, NetEvent, NetHandle, USB_TUNNEL_URL};
use crate::updater::{desktop_apk_url, format_progress_label, open_url, InstallOutcome};

const fn c32(rgb: theme::Rgb) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

#[allow(dead_code)]
#[derive(Clone, Copy)]
struct UiPalette {
    bg: Color32,
    topbar: Color32,
    panel: Color32,
    panel2: Color32,
    input_bg: Color32,
    btn_bg: Color32,
    btn_hover: Color32,
    btn_active: Color32,
    line: Color32,
    line2: Color32,
    line_hover: Color32,
    text: Color32,
    dim: Color32,
    dim2: Color32,
    amber: Color32,
    amber_hover: Color32,
    amber_dark: Color32,
    amber_chip_bg: Color32,
    amber_chip_border: Color32,
    amber_playing_bg: Color32,
    accent_selection: Color32,
    is_light: bool,
}

impl UiPalette {
    const DEFAULT: Self = Self {
        bg: c32(theme::BG),
        topbar: c32(theme::TOPBAR),
        panel: c32(theme::PANEL),
        panel2: c32(theme::PANEL2),
        input_bg: c32(theme::INPUT_BG),
        btn_bg: c32(theme::BTN_BG),
        btn_hover: c32(theme::BTN_HOVER),
        btn_active: c32(theme::BTN_ACTIVE),
        line: c32(theme::LINE),
        line2: c32(theme::LINE2),
        line_hover: c32(theme::LINE_HOVER),
        text: c32(theme::TEXT),
        dim: c32(theme::DIM),
        dim2: c32(theme::DIM2),
        amber: c32(theme::AMBER),
        amber_hover: c32(theme::AMBER_HOVER),
        amber_dark: c32(theme::AMBER_DARK),
        amber_chip_bg: c32(theme::AMBER_CHIP_BG),
        amber_chip_border: c32(theme::AMBER_CHIP_BORDER),
        amber_playing_bg: c32(theme::AMBER_PLAYING_BG),
        accent_selection: c32(theme::AMBER_SELECTION),
        is_light: false,
    };

    fn from_theme(p: &ThemePalette) -> Self {
        Self {
            bg: c32(p.bg),
            topbar: c32(p.topbar),
            panel: c32(p.panel),
            panel2: c32(p.panel2),
            input_bg: c32(p.input_bg),
            btn_bg: c32(p.btn_bg),
            btn_hover: c32(p.btn_hover),
            btn_active: c32(p.btn_active),
            line: c32(p.line),
            line2: c32(p.line2),
            line_hover: c32(p.line_hover),
            text: c32(p.text),
            dim: c32(p.dim),
            dim2: c32(p.dim2),
            amber: c32(p.accent),
            amber_hover: c32(p.accent_hover),
            amber_dark: c32(p.accent_dark),
            amber_chip_bg: c32(p.accent_chip_bg),
            amber_chip_border: c32(p.accent_chip_border),
            amber_playing_bg: c32(p.accent_playing_bg),
            accent_selection: c32(p.accent_selection),
            is_light: p.is_light,
        }
    }
}

std::thread_local! {
    static UI_PAL: std::cell::Cell<UiPalette> = const { std::cell::Cell::new(UiPalette::DEFAULT) };
}

fn pal() -> UiPalette {
    UI_PAL.with(|cell| cell.get())
}

fn set_ui_palette(theme_pal: &ThemePalette) {
    let next = UiPalette::from_theme(theme_pal);
    UI_PAL.with(|cell| cell.set(next));
}
const RED: Color32 = c32(theme::RED);
const RED_SOFT: Color32 = c32(theme::RED_SOFT);
const RED_BG_DEEP: Color32 = c32(theme::RED_BG_DEEP);
const RED_BORDER_STRONG: Color32 = c32(theme::RED_BORDER_STRONG);
const GREEN: Color32 = c32(theme::GREEN);

#[derive(Clone, Copy, PartialEq, Eq)]
enum PhoneTab {
    Mixer,
    Pads,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VolumeKeyMode {
    SystemAudio,
    MasterGain,
    SceneCue,
}

pub struct MixerApp {
    net: NetHandle,
    events: std::sync::mpsc::Receiver<NetEvent>,
    server_input: String,
    status: ConnStatus,
    info: Option<InfoResponse>,
    state: Option<DesktopState>,
    library: Vec<Track>,
    track_index: HashMap<String, Track>,
    scenes: Vec<Scene>,
    track_config: TrackConfig,
    mixers: usize,
    desktops: usize,
    last_seen: Option<Instant>,
    toast: Option<(String, Instant)>,
    conn_expanded: bool,
    tab: PhoneTab,
    pad_search: String,
    last_synced_lib_count: usize,
    pin_required: bool,
    pin_input: String,
    midi_status: MidiStatusSummary,
    update_check: Option<UpdateCheck>,
    update_checking: bool,
    update_manual_check: bool,
    update_error: Option<String>,
    update_downloading: bool,
    update_progress: (u64, u64),
    update_dismissed: bool,
    keep_awake: bool,
    haptics_enabled: bool,
    volume_mode: VolumeKeyMode,
    midi_guide_open: bool,
    bt_open: bool,
    bt_scanning: bool,
    bt_devices: Vec<BtDeviceInfo>,
    bt_error: Option<String>,
    // Note: DEFAULT and from_theme no longer need amber_sub
    theme_sync_laptop: bool,
    local_theme: ThemeConfig,
    applied_theme: Option<ThemeConfig>,
    theme_open: bool,
    active_drag_master: Option<Instant>,
    active_drag_gain: HashMap<u64, (f32, Instant)>,
    active_seek_iid: Option<(u64, f32)>,
    lib_refresh_at: Option<Instant>,
}

impl MixerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_style(&cc.egui_ctx);
        let (net, events) = spawn_net(cc.egui_ctx.clone());
        net.discover();
        net.check_update();
        Self {
            net,
            events,
            server_input: String::new(),
            status: ConnStatus::Looking,
            info: None,
            state: None,
            library: Vec::new(),
            track_index: HashMap::new(),
            scenes: Vec::new(),
            track_config: TrackConfig::default(),
            mixers: 0,
            desktops: 0,
            last_seen: None,
            toast: None,
            conn_expanded: true,
            tab: PhoneTab::Mixer,
            pad_search: String::new(),
            last_synced_lib_count: 0,
            pin_required: false,
            pin_input: String::new(),
            midi_status: crate::midi::probe_midi_status(),
            update_check: None,
            update_checking: true,
            update_manual_check: false,
            update_error: None,
            update_downloading: false,
            update_progress: (0, 0),
            update_dismissed: false,
            keep_awake: true,
            haptics_enabled: true,
            volume_mode: VolumeKeyMode::MasterGain,
            midi_guide_open: false,
            bt_open: false,
            bt_scanning: false,
            bt_devices: Vec::new(),
            bt_error: None,
            theme_sync_laptop: true,
            local_theme: ThemeConfig::default(),
            applied_theme: None,
            theme_open: false,
            active_drag_master: None,
            active_drag_gain: HashMap::new(),
            active_seek_iid: None,
            lib_refresh_at: None,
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
                        self.pin_required = false;
                        crate::device::set_keep_awake(self.keep_awake);
                    } else {
                        crate::device::set_keep_awake(false);
                    }
                    self.status = status;
                }
                NetEvent::PinRequired(needed) => {
                    self.pin_required = needed;
                    if needed {
                        self.conn_expanded = true;
                        self.toast = Some(("Enter the Pairing PIN shown on Soundy Desktop".into(), Instant::now()));
                    }
                }
                NetEvent::Info(info) => {
                    self.info = Some(info);
                }
                NetEvent::Library(lib) => {
                    let mut idx = HashMap::with_capacity(lib.tracks.len());
                    for t in &lib.tracks {
                        idx.insert(t.id.clone(), t.clone());
                    }
                    self.last_synced_lib_count = lib.tracks.len();
                    self.lib_refresh_at = None;
                    self.library = lib.tracks;
                    self.track_index = idx;
                    self.scenes = lib.scenes;
                }
                NetEvent::TrackConfig(cfg) => {
                    self.track_config = cfg;
                }
                NetEvent::State(mut state) => {
                    if let Some(st) = &mut state {
                        if (st.library_count != self.last_synced_lib_count
                            || st.scene.total != self.scenes.len())
                            && self
                                .lib_refresh_at
                                .map(|at| at.elapsed() > Duration::from_millis(1500))
                                .unwrap_or(true)
                        {
                            self.lib_refresh_at = Some(Instant::now());
                            self.net.refresh_library();
                        }
                        if self
                            .active_drag_master
                            .map(|at| at.elapsed() < Duration::from_millis(260))
                            .unwrap_or(false)
                        {
                            if let Some(prev) = &self.state {
                                st.master = prev.master;
                            }
                        }
                        self.active_drag_gain
                            .retain(|_, (_, at)| at.elapsed() < Duration::from_millis(260));
                        for t in &mut st.tracks {
                            if let Some((held_gain, _)) = self.active_drag_gain.get(&t.iid) {
                                t.gain = *held_gain;
                            }
                        }
                    }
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
                NetEvent::MidiStatus(summary) => {
                    self.midi_status = summary;
                }
                NetEvent::Toast(msg) => {
                    self.toast = Some((msg, Instant::now()));
                }
                NetEvent::BluetoothDevices(res) => {
                    self.bt_scanning = false;
                    match res {
                        Ok(list) => {
                            self.bt_error = if list.is_empty() {
                                Some("No paired devices found. Pair your laptop in Android Bluetooth Settings first.".into())
                            } else {
                                None
                            };
                            self.bt_devices = list;
                        }
                        Err(err) => {
                            self.bt_error = Some(err);
                        }
                    }
                }
                NetEvent::UpdateChecked(res) => {
                    self.update_checking = false;
                    let manual = self.update_manual_check;
                    self.update_manual_check = false;
                    match res {
                        Ok(check) => {
                            self.update_error = None;
                            if check.update_available {
                                self.update_dismissed = false;
                            } else if manual {
                                self.toast = Some((
                                    format!("Up to date (v{})", check.current_version),
                                    Instant::now(),
                                ));
                            }
                            self.update_check = Some(check);
                        }
                        Err(err) => {
                            if manual {
                                self.update_error = Some(err.clone());
                                self.update_dismissed = false;
                                self.toast = Some((err, Instant::now()));
                            }
                        }
                    }
                }
                NetEvent::UpdateProgress { done, total } => {
                    self.update_downloading = true;
                    self.update_progress = (done, total);
                }
                NetEvent::UpdateFinished(res) => {
                    self.update_downloading = false;
                    match res {
                        Ok(InstallOutcome::PromptLaunched) => {
                            self.update_error = None;
                            self.toast = Some((
                                "Installer opened - confirm Update on your phone.".into(),
                                Instant::now(),
                            ));
                        }
                        Ok(InstallOutcome::PermissionSettingsOpened) => {
                            self.update_error = Some(
                                "Enable 'Allow from this source' in Settings, then tap Install again."
                                    .into(),
                            );
                            self.toast = Some((
                                "Allow installs from Soundy, then tap Install again.".into(),
                                Instant::now(),
                            ));
                        }
                        Err(err) => {
                            self.update_error = Some(err.clone());
                            self.toast = Some((err, Instant::now()));
                        }
                    }
                }
            }
        }
    }

    fn permission(&self) -> MixerPermission {
        self.info
            .as_ref()
            .map(|i| i.permission)
            .unwrap_or(MixerPermission::Full)
    }

    fn can_mix(&self) -> bool {
        self.permission() != MixerPermission::ReadOnly
    }

    fn can_trigger(&self) -> bool {
        self.permission() == MixerPermission::Full
    }

    fn send(&self, cmd: MixerCommand) {
        let should_buzz = self.haptics_enabled
            && !matches!(
                cmd,
                MixerCommand::Gain { .. } | MixerCommand::Master { .. } | MixerCommand::Seek { .. }
            );
        if should_buzz {
            crate::device::trigger_haptic(16);
        }
        self.net.send(cmd);
    }

    fn ordered_library(&self) -> Vec<Track> {
        if self.track_config.order.is_empty() {
            return self.library.clone();
        }
        let mut out = Vec::with_capacity(self.library.len());
        let mut seen = HashSet::new();
        for id in &self.track_config.order {
            if let Some(t) = self.track_index.get(id) {
                if seen.insert(id.clone()) {
                    out.push(t.clone());
                }
            }
        }
        for t in &self.library {
            if seen.insert(t.id.clone()) {
                out.push(t.clone());
            }
        }
        out
    }

    fn interpolated_pos(&self, track: &TrackState) -> f32 {
        if track.pending_delay > 0.0 {
            return 0.0;
        }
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
            ConnStatus::Connecting(_) => (pal().amber, "CONNECTING"),
            ConnStatus::Looking => (pal().amber, "SCANNING"),
            ConnStatus::PinRequired => (pal().amber, "PIN NEEDED"),
            ConnStatus::Disconnected => (pal().dim, "OFFLINE"),
            ConnStatus::Error(_) => (RED, "RETRYING"),
        };

        Frame::new()
            .fill(pal().topbar)
            .stroke(Stroke::new(1.0, pal().line))
            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    brand_logo(ui);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add(Label::new(
                            RichText::new("SOUNDY").strong().size(16.0).color(pal().text),
                        ));
                        ui.add(Label::new(
                            RichText::new("MIXER").size(9.5).strong().color(pal().amber),
                        ));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        status_pill(ui, dot, label);
                        if ui.add(small_button(&format!("{} Theme", icons::PALETTE))).clicked() {
                            self.theme_open = true;
                        }
                    });
                });
            });
    }

    fn connection_panel(&mut self, ui: &mut egui::Ui) {
        let is_connected = matches!(self.status, ConnStatus::Connected(_));
        let expanded = !is_connected || self.conn_expanded;

        Frame::new()
            .fill(pal().panel)
            .stroke(Stroke::new(1.0, pal().line))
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
                                let via = if url.starts_with("bt://") {
                                    "BT"
                                } else if url == USB_TUNNEL_URL {
                                    "USB"
                                } else {
                                    "Wi-Fi"
                                };
                                let shown = url
                                    .trim_start_matches("http://")
                                    .trim_start_matches("bt://");
                                ui.add(
                                    Label::new(
                                        RichText::new(format!(
                                            "{via}: {shown}  (Mixers: {})",
                                            self.mixers
                                        ))
                                        .size(11.5)
                                        .color(pal().dim),
                                    )
                                    .truncate(),
                                );
                            } else {
                                ui.add(
                                    Label::new(
                                        RichText::new("LAPTOP CONNECTION")
                                            .size(10.5)
                                            .strong()
                                            .color(pal().dim),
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
                    TextEdit::singleline(&mut self.server_input)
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
                    if ui.add(secondary_button("Find (Wi-Fi / USB)")).clicked() {
                        self.net.discover();
                        self.status = ConnStatus::Looking;
                    }
                    if ui.add(secondary_button("ADB USB")).clicked() {
                        self.server_input = USB_TUNNEL_URL.to_string();
                        self.net.connect_usb();
                    }
                    let bt_lbl = if self.bt_scanning { "Scanning BT..." } else { "Bluetooth" };
                    if ui.add(secondary_button(bt_lbl)).clicked() {
                        self.bt_open = true;
                        self.bt_scanning = true;
                        self.bt_error = None;
                        self.net.scan_bluetooth();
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

                if self.bt_open {
                    ui.add_space(8.0);
                    Frame::new()
                        .fill(pal().panel2)
                        .stroke(Stroke::new(1.0, pal().line2))
                        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("PAIRED BLUETOOTH LAPTOPS")
                                        .size(10.5)
                                        .strong()
                                        .color(pal().amber),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(small_button("Hide")).clicked() {
                                        self.bt_open = false;
                                    }
                                    if ui.add(small_button("BT Settings")).clicked() {
                                        self.net.open_bluetooth_settings();
                                    }
                                    if ui
                                        .add_enabled(!self.bt_scanning, small_button("Rescan"))
                                        .clicked()
                                    {
                                        self.bt_scanning = true;
                                        self.bt_error = None;
                                        self.net.scan_bluetooth();
                                    }
                                });
                            });
                            if let Some(err) = &self.bt_error {
                                ui.add_space(4.0);
                                ui.add(Label::new(RichText::new(err).size(11.0).color(pal().amber)).wrap());
                            }
                            if !self.bt_devices.is_empty() {
                                ui.add_space(6.0);
                                let mut connect_dev: Option<BtDeviceInfo> = None;
                                ui.horizontal_wrapped(|ui| {
                                    for dev in &self.bt_devices {
                                        if ui.add(primary_button(&dev.name)).clicked() {
                                            connect_dev = Some(dev.clone());
                                        }
                                    }
                                });
                                if let Some(dev) = connect_dev {
                                    self.server_input = format!("bt://{}", dev.name);
                                    self.bt_open = false;
                                    self.net.connect_bluetooth(dev.address, dev.name);
                                }
                            }
                        });
                }

                ui.add_space(6.0);
                let detail = match &self.status {
                    ConnStatus::Connected(url) => {
                        let via = if url.starts_with("bt://") {
                            " via Bluetooth"
                        } else if url == USB_TUNNEL_URL {
                            " via USB"
                        } else {
                            ""
                        };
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
                    ConnStatus::PinRequired => {
                        "Pairing PIN required by desktop. Enter the PIN below to unlock."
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
                    pal().dim
                };
                ui.add(Label::new(RichText::new(detail).size(11.5).color(detail_color)).wrap());
                if let Some(note) = &self.midi_status.note {
                    ui.add_space(4.0);
                    ui.add(
                        Label::new(
                            RichText::new(format!("USB tip: {note}"))
                                .size(10.5)
                                .color(pal().dim2),
                        )
                        .wrap(),
                    );
                }
                if self.pin_required || self.info.as_ref().map(|i| i.pin_required).unwrap_or(false) {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let pin_resp = ui.add(
                            TextEdit::singleline(&mut self.pin_input)
                                .password(true)
                                .hint_text("Pairing PIN")
                                .desired_width((ui.available_width() - 96.0).max(110.0)),
                        );
                        let submit_pin = ui.add(primary_button("Unlock")).clicked()
                            || (pin_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                        if submit_pin {
                            self.net.set_pin(self.pin_input.clone());
                        }
                    });
                }

                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .selectable_label(self.keep_awake, "Keep Awake")
                        .clicked()
                    {
                        self.keep_awake = !self.keep_awake;
                        crate::device::set_keep_awake(self.keep_awake && is_connected);
                    }
                    if ui
                        .selectable_label(self.haptics_enabled, "Haptics")
                        .clicked()
                    {
                        self.haptics_enabled = !self.haptics_enabled;
                        if self.haptics_enabled {
                            crate::device::trigger_haptic(16);
                        }
                    }
                    let vol_lbl = match self.volume_mode {
                        VolumeKeyMode::SystemAudio => "Vol Keys: System",
                        VolumeKeyMode::MasterGain => "Vol Keys: Master",
                        VolumeKeyMode::SceneCue => "Vol Keys: Scene Cue",
                    };
                    if ui.add(small_button(vol_lbl)).clicked() {
                        self.volume_mode = match self.volume_mode {
                            VolumeKeyMode::SystemAudio => VolumeKeyMode::MasterGain,
                            VolumeKeyMode::MasterGain => VolumeKeyMode::SceneCue,
                            VolumeKeyMode::SceneCue => VolumeKeyMode::SystemAudio,
                        };
                    }
                    if ui.add(small_button("USB MIDI Guide")).clicked() {
                        self.midi_guide_open = true;
                    }
                    if ui.add(small_button("Theme")).clicked() {
                        self.theme_open = true;
                    }
                });

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let check_lbl = if self.update_checking {
                            "Checking..."
                        } else {
                            "Check Updates"
                        };
                        if ui
                            .add_enabled(
                                !self.update_checking && !self.update_downloading,
                                small_button(check_lbl),
                            )
                            .clicked()
                        {
                            self.update_checking = true;
                            self.update_manual_check = true;
                            self.update_error = None;
                            self.net.check_update();
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("App v{}", env!("CARGO_PKG_VERSION")))
                                    .size(10.5)
                                    .color(pal().dim2),
                            );
                        });
                    });
                });
            });
    }

    fn laptop_apk_update(&self) -> Option<(String, String)> {
        let base = match &self.status {
            ConnStatus::Connected(url) if !url.starts_with("bt://") => url,
            _ => return None,
        };
        let info = self.info.as_ref()?;
        let apk = info.apk.as_ref()?;
        if is_newer_version(env!("CARGO_PKG_VERSION"), &info.version) {
            Some((
                info.version.trim_start_matches(['v', 'V']).to_string(),
                desktop_apk_url(base, &apk.url),
            ))
        } else {
            None
        }
    }

    fn update_banner(&mut self, ui: &mut egui::Ui) {
        let gh_update = self
            .update_check
            .as_ref()
            .filter(|c| c.update_available)
            .cloned();
        let laptop_update = self.laptop_apk_update();
        let has_notice = self.update_downloading
            || self.update_error.is_some()
            || (!self.update_dismissed && (gh_update.is_some() || laptop_update.is_some()));

        if !has_notice {
            return;
        }

        let target_ver = gh_update
            .as_ref()
            .map(|c| c.latest_version.clone())
            .or_else(|| laptop_update.as_ref().map(|(v, _)| v.clone()));

        Frame::new()
            .fill(pal().panel)
            .stroke(Stroke::new(1.0, pal().amber_chip_border))
            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !self.update_downloading
                            && ui.add(small_button("Dismiss")).clicked()
                        {
                            self.update_dismissed = true;
                            self.update_error = None;
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let headline = if self.update_downloading {
                                "DOWNLOADING APP UPDATE".to_string()
                            } else if let Some(ver) = &target_ver {
                                format!("UPDATE AVAILABLE: v{ver}")
                            } else {
                                "APP UPDATE".to_string()
                            };
                            ui.add(
                                Label::new(RichText::new(headline).size(11.0).strong().color(pal().amber))
                                    .truncate(),
                            );
                        });
                    });
                });

                if self.update_downloading {
                    let (done, total) = self.update_progress;
                    ui.add_space(6.0);
                    let ratio = if total > 0 {
                        (done as f32 / total as f32).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let (bar, _) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 8.0),
                        Sense::hover(),
                    );
                    let painter = ui.painter();
                    painter.rect_filled(bar, CornerRadius::same(4), pal().input_bg);
                    if ratio > 0.0 {
                        let mut fill = bar;
                        fill.set_width((bar.width() * ratio).max(4.0));
                        painter.rect_filled(fill, CornerRadius::same(4), pal().amber);
                    }
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format_progress_label(done, total))
                            .size(11.0)
                            .color(pal().dim),
                    );
                } else {
                    if let Some(err) = &self.update_error {
                        ui.add_space(4.0);
                        ui.add(Label::new(RichText::new(err).size(11.0).color(RED_SOFT)).wrap());
                    }

                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if let Some(check) = &gh_update {
                            if let Some(apk_url) = &check.android_url {
                                if ui
                                    .add(primary_button(&format!("Install v{}", check.latest_version)))
                                    .clicked()
                                {
                                    self.update_downloading = true;
                                    self.update_progress = (0, check.android_bytes);
                                    self.update_error = None;
                                    self.net.install_update(apk_url.clone());
                                }
                            }
                            if ui.add(secondary_button("Release Notes")).clicked() {
                                if let Err(err) = open_url(&check.html_url) {
                                    self.toast = Some((err, Instant::now()));
                                }
                            }
                        }
                        if let Some((ver, local_url)) = &laptop_update {
                            if ui
                                .add(secondary_button(&format!("Install from Laptop (v{ver})")))
                                .clicked()
                            {
                                self.update_downloading = true;
                                self.update_progress = (0, 0);
                                self.update_error = None;
                                self.net.install_update(local_url.clone());
                            }
                        }
                    });
                }
            });
    }

    fn cue_transport_bar(&mut self, ui: &mut egui::Ui, state: &DesktopState) {
        let next_name = state
            .next_scene
            .as_ref()
            .map(|n| n.label.clone())
            .unwrap_or_else(|| if state.scene.total > 0 { "END".to_string() } else { "-".to_string() });
        let can_trig = self.can_trigger();

        Frame::new()
            .fill(pal().panel)
            .stroke(Stroke::new(1.0, pal().line))
            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let next_btn = Button::new(
                            RichText::new(format!("{} NEXT: {}", icons::SKIP_NEXT, shorten(&next_name, 13)))
                                .size(12.0)
                                .strong()
                                .color(pal().amber_dark),
                        )
                        .fill(pal().amber)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                        .min_size(Vec2::new(0.0, 36.0));
                        if ui.add_enabled(can_trig, next_btn).clicked() {
                            self.send(MixerCommand::NextScene);
                        }
                        if ui
                            .add_enabled(can_trig, secondary_button(&format!("{} Prev", icons::SKIP_PREV)))
                            .clicked()
                        {
                            self.send(MixerCommand::PrevScene);
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.add(
                                    Label::new(
                                        RichText::new("ACTIVE SCENE")
                                            .size(9.5)
                                            .strong()
                                            .color(pal().dim2),
                                    )
                                    .truncate(),
                                );
                                ui.add(
                                    Label::new(
                                        RichText::new(&state.scene.label)
                                            .size(13.5)
                                            .strong()
                                            .color(pal().text),
                                    )
                                    .truncate(),
                                );
                            });
                        });
                    });
                });
            });
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui, live_count: usize) {
        let gap = 8.0;
        let tab_w = ((ui.available_width() - gap) * 0.5).max(100.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let mixer_active = self.tab == PhoneTab::Mixer;
            let mixer_btn = Button::new(
                RichText::new(format!("{} Mixer ({live_count})", icons::TUNE))
                    .size(13.0)
                    .strong()
                    .color(if mixer_active { pal().amber_dark } else { pal().text }),
            )
            .fill(if mixer_active { pal().amber } else { pal().btn_bg })
            .stroke(Stroke::new(1.0, if mixer_active { pal().amber } else { pal().line2 }))
            .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
            .min_size(Vec2::new(tab_w, 38.0));
            if ui.add(mixer_btn).clicked() {
                self.tab = PhoneTab::Mixer;
            }

            let pads_active = self.tab == PhoneTab::Pads;
            let pads_btn = Button::new(
                RichText::new(format!("{} Pads ({})", icons::GRID_VIEW, self.library.len()))
                    .size(13.0)
                    .strong()
                    .color(if pads_active { pal().amber_dark } else { pal().text }),
            )
            .fill(if pads_active { pal().amber } else { pal().btn_bg })
            .stroke(Stroke::new(1.0, if pads_active { pal().amber } else { pal().line2 }))
            .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
            .min_size(Vec2::new(tab_w, 38.0));
            if ui.add(pads_btn).clicked() {
                self.tab = PhoneTab::Pads;
                self.net.refresh_library();
            }
        });
    }

    fn master_panel(&mut self, ui: &mut egui::Ui, state: &DesktopState) {
        let can_mix = self.can_mix();
        Frame::new()
            .fill(pal().panel)
            .stroke(Stroke::new(
                1.0,
                if state.master_muted { pal().amber_chip_border } else { pal().line },
            ))
            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let mut master = state.master.clamp(0.0, 1.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let m_btn = if state.master_muted {
                            Button::new(
                                RichText::new(format!("{} UNMUTE", icons::VOLUME_UP))
                                    .size(11.0)
                                    .strong()
                                    .color(pal().amber_dark),
                            )
                            .fill(pal().amber)
                            .stroke(Stroke::NONE)
                        } else {
                            Button::new(
                                RichText::new(format!("{} MUTE", icons::VOLUME_OFF))
                                    .size(11.0)
                                    .strong()
                                    .color(pal().text),
                            )
                            .fill(pal().btn_bg)
                            .stroke(Stroke::new(1.0, pal().line2))
                        }
                        .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
                        .min_size(Vec2::new(76.0, 32.0));
                        if ui.add_enabled(can_mix, m_btn).clicked() {
                            let next = !state.master_muted;
                            self.send(MixerCommand::MasterMute { value: next });
                            if let Some(s) = &mut self.state {
                                s.master_muted = next;
                            }
                        }
                        if state.master_clipping {
                            Frame::new()
                                .fill(RED_BG_DEEP)
                                .stroke(Stroke::new(1.0, RED))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::symmetric(6, 2))
                                .show(ui, |ui| {
                                    ui.label(RichText::new("CLIP").size(10.0).strong().color(RED_SOFT));
                                });
                        }
                        ui.label(
                            RichText::new(if state.master_muted {
                                format!("MUTED ({}%)", (master * 100.0).round() as i32)
                            } else {
                                format!("{}%", (master * 100.0).round() as i32)
                            })
                            .size(15.5)
                            .strong()
                            .color(pal().amber),
                        );
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(
                                Label::new(
                                    RichText::new(format!("{} MASTER VOLUME", icons::VOLUME_UP))
                                        .size(11.5)
                                        .strong()
                                        .color(pal().dim),
                                )
                                .truncate(),
                            );
                        });
                    });
                });
                ui.add_space(6.0);
                let accent = if state.master_muted {
                    pal().amber_chip_border
                } else {
                    pal().amber
                };
                ui.add_enabled_ui(can_mix, |ui| {
                    let resp = big_fader(ui, &mut master, 0.0..=1.0, None, accent, 54.0);
                    if resp.dragged() {
                        self.active_drag_master = Some(Instant::now());
                    }
                    if resp.changed() {
                        self.active_drag_master = Some(Instant::now());
                        self.send(MixerCommand::Master { value: master });
                        if let Some(s) = &mut self.state {
                            s.master = master;
                        }
                    }
                });
                ui.add_space(4.0);
                vu_meter_bar(
                    ui,
                    "master_vu",
                    ui.available_width(),
                    6.0,
                    state.master_peak,
                    state.master_clipping,
                );
            });
    }

    fn track_card(&mut self, ui: &mut egui::Ui, track: &TrackState) {
        let pos = self.interpolated_pos(track);
        let can_mix = self.can_mix();
        Frame::new()
            .fill(pal().panel2)
            .stroke(Stroke::new(
                1.0,
                if track.muted { pal().amber_chip_border } else { pal().line },
            ))
            .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());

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
                                    RichText::new(&track.name).size(15.0).strong().color(pal().text),
                                )
                                .truncate(),
                            );
                        });
                    });
                });

                ui.add_space(6.0);
                if track.pending_delay > 0.0 {
                    ui.label(
                        RichText::new(format!("Starts in {:.1}s...", track.pending_delay))
                            .size(12.0)
                            .strong()
                            .color(pal().amber),
                    );
                } else {
                    let sense = if can_mix && track.duration > 0.0 {
                        Sense::click_and_drag()
                    } else {
                        Sense::hover()
                    };
                    let (bar_hit, bar_resp) =
                        ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), sense);
                    let mut display_pos = pos;
                    if can_mix && track.duration > 0.0 {
                        if let Some((sid, target)) = self.active_seek_iid {
                            if sid == track.iid {
                                display_pos = target;
                            }
                        }
                        if bar_resp.dragged() || bar_resp.clicked() {
                            if let Some(p) = bar_resp.interact_pointer_pos() {
                                let norm = ((p.x - bar_hit.left()) / bar_hit.width().max(1.0))
                                    .clamp(0.0, 1.0);
                                let target_pos = norm * track.duration;
                                display_pos = target_pos;
                                self.active_seek_iid = Some((track.iid, target_pos));
                                if bar_resp.clicked() {
                                    self.send(MixerCommand::Seek {
                                        iid: track.iid,
                                        pos: target_pos,
                                    });
                                    self.active_seek_iid = None;
                                }
                            }
                        } else if bar_resp.drag_stopped() {
                            if let Some((sid, target_pos)) = self.active_seek_iid.take() {
                                if sid == track.iid {
                                    self.send(MixerCommand::Seek {
                                        iid: track.iid,
                                        pos: target_pos,
                                    });
                                    if let Some(state) = &mut self.state {
                                        if let Some(t) =
                                            state.tracks.iter_mut().find(|t| t.iid == track.iid)
                                        {
                                            t.pos = target_pos;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    let ratio = if track.duration > 0.0 {
                        (display_pos / track.duration).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let bar = egui::Rect::from_center_size(
                        bar_hit.center(),
                        Vec2::new(bar_hit.width(), 8.0),
                    );
                    let painter = ui.painter();
                    painter.rect_filled(bar, CornerRadius::same(4), pal().input_bg);
                    if ratio > 0.0 {
                        let mut fill = bar;
                        fill.set_width((bar.width() * ratio).max(4.0));
                        painter.rect_filled(fill, CornerRadius::same(4), pal().amber);
                    }
                    if track.duration > 0.0 {
                        let kx = bar.left() + bar.width() * ratio;
                        painter.circle_filled(
                            egui::pos2(kx.clamp(bar.left() + 6.0, bar.right() - 6.0), bar.center().y),
                            6.5,
                            if bar_resp.dragged() { pal().amber_hover } else { pal().text },
                        );
                    }
                    ui.add_space(3.0);
                    vu_meter_bar(ui, ("track_vu", track.iid), ui.available_width(), 5.0, track.peak, track.peak >= 0.99);
                }

                ui.add_space(4.0);
                split_header_row(
                    ui,
                    RichText::new(format!("{} / {}", fmt_time(pos), fmt_time(track.duration)))
                        .size(11.0)
                        .color(pal().dim),
                    |ui| {
                        ui.label(
                            RichText::new(if track.looping { "LOOP" } else { "ONE-SHOT" })
                                .size(10.5)
                                .strong()
                                .color(if track.looping { pal().amber } else { pal().dim2 }),
                        );
                    },
                );

                ui.add_space(8.0);
                let mut gain = track.gain.clamp(0.0, theme::TRACK_GAIN_MAX);
                split_header_row(
                    ui,
                    RichText::new("VOLUME").size(10.5).strong().color(pal().dim),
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
                                .color(if track.muted { pal().amber } else { pal().text }),
                        );
                    },
                );
                ui.add_space(6.0);
                let slider_fill = if track.muted { pal().amber_chip_border } else { pal().amber };
                ui.add_enabled_ui(can_mix, |ui| {
                    let slider = big_fader(
                        ui,
                        &mut gain,
                        0.0..=theme::TRACK_GAIN_MAX,
                        Some(1.0),
                        slider_fill,
                        52.0,
                    );
                    if slider.dragged() {
                        self.active_drag_gain
                            .insert(track.iid, (gain, Instant::now()));
                    }
                    if slider.changed() {
                        self.active_drag_gain
                            .insert(track.iid, (gain, Instant::now()));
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
                });

                ui.add_space(8.0);
                let avail_w = ui.available_width();
                let compact_2x2 = avail_w < 360.0;
                let btn_gap = 6.0;
                let btn_w = if compact_2x2 {
                    ((avail_w - btn_gap) * 0.5).max(60.0)
                } else {
                    ((avail_w - btn_gap * 3.0) / 4.0).max(52.0)
                };
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(btn_gap, btn_gap);
                    ui.spacing_mut().button_padding = Vec2::new(6.0, 6.0);
                    let mute_btn = if track.muted {
                        Button::new(
                            RichText::new(format!("{} UNMUTE", icons::VOLUME_UP))
                                .size(10.5)
                                .strong()
                                .color(pal().amber_dark),
                        )
                        .fill(pal().amber)
                        .stroke(Stroke::NONE)
                    } else {
                        Button::new(
                            RichText::new(format!("{} MUTE", icons::VOLUME_OFF))
                                .size(10.5)
                                .strong()
                                .color(pal().text),
                        )
                        .fill(pal().btn_bg)
                        .stroke(Stroke::new(1.0, pal().line2))
                    }
                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                    .min_size(Vec2::new(btn_w, 40.0));
                    if ui.add_enabled(can_mix, mute_btn).clicked() {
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

                    let loop_btn = Button::new(
                        RichText::new(if track.looping {
                            format!("{} LOOP", icons::REPEAT)
                        } else {
                            "1-SHOT".to_string()
                        })
                        .size(10.5)
                        .strong()
                        .color(if track.looping { pal().amber } else { pal().text }),
                    )
                    .fill(if track.looping { pal().amber_chip_bg } else { pal().btn_bg })
                    .stroke(Stroke::new(
                        1.0,
                        if track.looping { pal().amber_chip_border } else { pal().line2 },
                    ))
                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                    .min_size(Vec2::new(btn_w, 40.0));
                    if ui.add_enabled(can_mix, loop_btn).clicked() {
                        let next_loop = !track.looping;
                        self.send(MixerCommand::Loop {
                            iid: track.iid,
                            value: next_loop,
                        });
                        if let Some(state) = &mut self.state {
                            if let Some(t) = state.tracks.iter_mut().find(|t| t.iid == track.iid) {
                                t.looping = next_loop;
                            }
                        }
                    }

                    let fade_btn = Button::new(
                        RichText::new(format!("{} FADE", icons::TUNE))
                            .size(10.5)
                            .strong()
                            .color(pal().amber),
                    )
                    .fill(pal().amber_chip_bg)
                    .stroke(Stroke::new(1.0, pal().amber_chip_border))
                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                    .min_size(Vec2::new(btn_w, 40.0));
                    if ui.add_enabled(can_mix, fade_btn).clicked() {
                        self.send(MixerCommand::FadeOut {
                            iid: track.iid,
                            duration: Some(2.0),
                        });
                        if let Some(state) = &mut self.state {
                            state.tracks.retain(|t| t.iid != track.iid);
                        }
                    }

                    let stop = Button::new(
                        RichText::new(format!("{} STOP", icons::STOP))
                            .size(10.5)
                            .strong()
                            .color(RED_SOFT),
                    )
                    .fill(RED_BG_DEEP)
                    .stroke(Stroke::new(1.0, RED_BORDER_STRONG))
                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                    .min_size(Vec2::new(btn_w, 40.0));
                    if ui.add_enabled(can_mix, stop).clicked() {
                        self.send(MixerCommand::Stop { iid: track.iid });
                        if let Some(state) = &mut self.state {
                            state.tracks.retain(|t| t.iid != track.iid);
                        }
                    }
                });
            });
    }

    fn pads_tab(&mut self, ui: &mut egui::Ui, state: &DesktopState) {
        let can_trig = self.can_trigger();
        let active_key = state.scene.key.clone();

        // Scene pills bar.
        Frame::new()
            .fill(pal().panel)
            .stroke(Stroke::new(1.0, pal().line))
            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(small_button(&format!("{} Refresh", icons::REFRESH))).clicked() {
                            self.net.refresh_library();
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("{} SCENES", icons::QUEUE_MUSIC))
                                    .size(10.5)
                                    .strong()
                                    .color(pal().dim),
                            );
                        });
                    });
                });
                ui.add_space(6.0);
                ScrollArea::horizontal()
                    .id_salt("phone_scenes_hscroll")
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let all_active = active_key.is_none();
                            let all_btn = Button::new(
                                RichText::new("All sounds")
                                    .size(12.0)
                                    .strong()
                                    .color(if all_active { pal().amber_dark } else { pal().text }),
                            )
                            .fill(if all_active { pal().amber } else { pal().btn_bg })
                            .stroke(Stroke::new(1.0, if all_active { pal().amber } else { pal().line2 }))
                            .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
                            .min_size(Vec2::new(0.0, 34.0));
                            if ui.add_enabled(can_trig, all_btn).clicked() {
                                self.send(MixerCommand::SelectScene { scene_id: None });
                            }

                            for scene in &self.scenes {
                                let selected = active_key.as_deref() == Some(scene.id.as_str());
                                let btn = Button::new(
                                    RichText::new(&scene.name)
                                        .size(12.0)
                                        .strong()
                                        .color(if selected { pal().amber_dark } else { pal().text }),
                                )
                                .fill(if selected { pal().amber } else { pal().btn_bg })
                                .stroke(Stroke::new(1.0, if selected { pal().amber } else { pal().line2 }))
                                .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
                                .min_size(Vec2::new(0.0, 34.0));
                                if ui.add_enabled(can_trig, btn).clicked() {
                                    self.send(MixerCommand::SelectScene {
                                        scene_id: Some(scene.id.clone()),
                                    });
                                }
                            }
                        });
                    });
            });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !self.pad_search.is_empty() && ui.add(small_button("Clear")).clicked() {
                    self.pad_search.clear();
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(
                        TextEdit::singleline(&mut self.pad_search)
                            .hint_text("Filter sounds...")
                            .desired_width((ui.available_width() - 4.0).max(80.0)),
                    );
                });
            });
        });
        ui.add_space(8.0);

        let scene_tracks: Vec<Track> = match &active_key {
            Some(sid) => match self.scenes.iter().find(|s| &s.id == sid) {
                Some(scene) => scene
                    .tracks
                    .iter()
                    .filter_map(|id| self.track_index.get(id).cloned())
                    .collect(),
                None => self.ordered_library(),
            },
            None => self.ordered_library(),
        };
        let query = self.pad_search.trim().to_lowercase();
        let filtered: Vec<Track> = scene_tracks
            .into_iter()
            .filter(|t| {
                query.is_empty()
                    || format!("{} {}", t.name, t.folder)
                        .to_lowercase()
                        .contains(&query)
            })
            .collect();

        if filtered.is_empty() {
            empty_box(
                ui,
                "No sounds shown",
                "Try Refresh, pick All sounds, or clear your filter.",
            );
            return;
        }

        let playing_ids: HashSet<&str> = state
            .tracks
            .iter()
            .map(|t| t.track_id.as_str())
            .collect();
        let gap = 8.0;
        let avail = ui.available_width().max(160.0);
        let cols = if avail >= 600.0 { 3 } else { 2 };
        let pad_w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).max(110.0);
        let mut clicked_play: Option<(String, bool)> = None;

        Grid::new("phone_pads_grid")
            .num_columns(cols)
            .spacing(Vec2::new(gap, gap))
            .show(ui, |ui| {
                for (i, track) in filtered.iter().enumerate() {
                    let is_playing = playing_ids.contains(track.id.as_str());
                    let defaults = self.track_config.settings.get(&track.id);
                    let custom_rgb = defaults.and_then(|d| d.color);
                    let category = defaults.map(|d| d.category).unwrap_or(PadCategory::Default);
                    let custom_c32 = custom_rgb.map(|c| Color32::from_rgb(c[0], c[1], c[2]));
                    let pad_anim_id = ui.scope_id().with(("mob_pad", &track.id));
                    let play_t = ui.ctx().animate_bool_with_time(pad_anim_id.with("play"), is_playing, 0.14);
                    let base_fill = if let Some(rgb) = custom_rgb {
                        let [pr, pg, pb] = theme::mix_rgb(
                            [pal().panel2.r(), pal().panel2.g(), pal().panel2.b()],
                            rgb,
                            0.14,
                        );
                        Color32::from_rgb(pr, pg, pb)
                    } else {
                        pal().panel2
                    };
                    let fill = lerp_color(base_fill, pal().amber_playing_bg, play_t);
                    let border = lerp_color(custom_c32.unwrap_or(pal().line), pal().amber, play_t);
                    let (rect, resp) = ui.allocate_exact_size(
                        Vec2::new(pad_w, 72.0),
                        if can_trig { Sense::click() } else { Sense::hover() },
                    );
                    let painter = ui.painter();
                    painter.rect_filled(rect, CornerRadius::same(theme::RADIUS_ROW), fill);
                    painter.rect_stroke(
                        rect,
                        CornerRadius::same(theme::RADIUS_ROW),
                        Stroke::new(if custom_c32.is_some() { 1.5 } else { 1.0 + play_t * 0.5 }, border),
                        StrokeKind::Inside,
                    );
                    if let Some(accent_bar) = custom_c32 {
                        let stripe = egui::Rect::from_min_max(
                            rect.min + Vec2::new(1.5, 4.0),
                            egui::pos2(rect.left() + 5.5, rect.bottom() - 4.0),
                        );
                        painter.rect_filled(stripe, CornerRadius::same(2), accent_bar);
                    }
                    let inner = rect.shrink2(Vec2::new(12.0, 9.0));
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(inner)
                            .layout(Layout::top_down(Align::LEFT)),
                    );
                    child.set_clip_rect(rect.shrink(4.0));
                    child.style_mut().interaction.selectable_labels = false;
                    child.add(
                        Label::new(
                            RichText::new(&track.name)
                                .size(13.5)
                                .strong()
                                .color(pal().text),
                        )
                        .truncate()
                        .selectable(false)
                        .sense(Sense::empty()),
                    );
                    let folder_text = if track.folder.is_empty() {
                        "Library"
                    } else {
                        track.folder.as_str()
                    };
                    let sub_text = if category != PadCategory::Default {
                        format!("[{}] {}", category.short_tag(), folder_text)
                    } else {
                        folder_text.to_string()
                    };
                    child.add(
                        Label::new(
                            RichText::new(sub_text)
                                .size(10.0)
                                .color(custom_c32.unwrap_or(pal().dim2)),
                        )
                        .truncate()
                        .selectable(false)
                        .sense(Sense::empty()),
                    );
                    if is_playing {
                        ui.painter().with_clip_rect(rect.shrink(4.0)).text(
                            rect.left_bottom() + Vec2::new(10.0, -7.0),
                            egui::Align2::LEFT_BOTTOM,
                            "PLAYING (tap to stop)",
                            egui::FontId::proportional(9.5),
                            pal().amber,
                        );
                    }
                    if resp.clicked() {
                        clicked_play = Some((track.id.clone(), is_playing));
                    }
                    if (i + 1) % cols == 0 {
                        ui.end_row();
                    }
                }
            });

        if let Some((tid, is_playing)) = clicked_play {
            if is_playing {
                self.send(MixerCommand::StopTrack { track_id: tid });
            } else {
                self.send(MixerCommand::Play {
                    track_id: tid,
                    scene_id: active_key,
                });
            }
        }
    }
    fn android_theme_modal(&mut self, ctx: &egui::Context) {
        if !self.theme_open {
            return;
        }
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("android_theme_modal")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 36.0).clamp(240.0, 440.0));
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("THEMES & COLORS")
                        .size(14.0)
                        .strong()
                        .color(pal().amber),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(small_button("Close")).clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(6.0);
            if ui
                .checkbox(
                    &mut self.theme_sync_laptop,
                    "Sync with Laptop Desktop Theme",
                )
                .changed()
            {
                self.applied_theme = None;
            }
            if self.theme_sync_laptop {
                if let Some(desktop_theme) = self.state.as_ref().and_then(|s| s.theme.as_ref()) {
                    ui.label(
                        RichText::new(format!("Synced: {}", desktop_theme.preset.label()))
                            .size(11.0)
                            .color(pal().dim),
                    );
                } else {
                    ui.label(
                        RichText::new("Waiting for laptop theme (using local fallback).")
                            .size(11.0)
                            .color(pal().dim),
                    );
                }
            }
            ui.add_space(6.0);
            ui.add_enabled_ui(!self.theme_sync_laptop, |ui| {
                ui.label(
                    RichText::new("Phone Theme Override")
                        .size(11.5)
                        .strong()
                        .color(pal().text),
                );
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for preset in ThemePreset::ALL {
                        let active = self.local_theme.preset == preset;
                        let [r, g, b] = preset.default_accent();
                        let stroke = if active {
                            Stroke::new(1.5, pal().amber)
                        } else {
                            Stroke::new(1.0, Color32::from_rgb(r, g, b))
                        };
                        if ui
                            .add(
                                Button::new(
                                    RichText::new(preset.label()).size(11.5).color(pal().text),
                                )
                                .fill(if active { pal().amber_chip_bg } else { pal().btn_bg })
                                .stroke(stroke)
                                .min_size(Vec2::new(0.0, 32.0)),
                            )
                            .clicked()
                        {
                            self.local_theme.preset = preset;
                            self.applied_theme = None;
                        }
                    }
                });
                ui.add_space(8.0);
                let mut use_accent = self.local_theme.custom_accent.is_some();
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut use_accent, "Custom Accent").changed() {
                        self.local_theme.custom_accent = if use_accent {
                            Some(self.local_theme.preset.default_accent())
                        } else {
                            None
                        };
                        self.applied_theme = None;
                    }
                    let mut rgb = self
                        .local_theme
                        .custom_accent
                        .unwrap_or_else(|| self.local_theme.preset.default_accent());
                    ui.add_enabled_ui(use_accent, |ui| {
                        if ui.color_edit_button_srgb(&mut rgb).changed() {
                            self.local_theme.custom_accent = Some(rgb);
                            self.applied_theme = None;
                        }
                    });
                });
                let mut use_bg = self.local_theme.custom_bg.is_some();
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut use_bg, "Custom Background").changed() {
                        self.local_theme.custom_bg = if use_bg {
                            Some(self.local_theme.preset.default_bg())
                        } else {
                            None
                        };
                        self.applied_theme = None;
                    }
                    let mut rgb = self
                        .local_theme
                        .custom_bg
                        .unwrap_or_else(|| self.local_theme.preset.default_bg());
                    ui.add_enabled_ui(use_bg, |ui| {
                        if ui.color_edit_button_srgb(&mut rgb).changed() {
                            self.local_theme.custom_bg = Some(rgb);
                            self.applied_theme = None;
                        }
                    });
                });
                ui.add_space(4.0);
                if ui.add(small_button("Reset Custom Colors")).clicked() {
                    self.local_theme.custom_accent = None;
                    self.local_theme.custom_bg = None;
                    self.local_theme.custom_panel = None;
                    self.applied_theme = None;
                }
            });
            ui.add_space(8.0);
            if ui.add(primary_button("Done")).clicked() {
                close = true;
            }
        });
        if close || modal.should_close() {
            self.theme_open = false;
        }
    }

    fn mobile_midi_guide_modal(&mut self, ctx: &egui::Context) {
        if !self.midi_guide_open {
            return;
        }
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("android_midi_guide")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 36.0).clamp(240.0, 440.0));
            ui.label(
                RichText::new("PHONE USB MIDI GUIDE")
                    .size(13.0)
                    .strong()
                    .color(pal().amber),
            );
            ui.add_space(6.0);
            let tips = [
                "1. Connect phone to laptop with a USB data cable.",
                "2. Open Android USB Preferences (tap the USB notification) and switch mode to MIDI for controller apps, OR USB Tethering for full Soundy live sync without Developer Options.",
                "3. On Desktop, open Audio -> MIDI Learn & Mappings... and click Scan Ports.",
                "4. Built-in default MIDI map: CC 7 = Master, CC 16-23 = Live Faders, Notes 0-63 = Active Scene Pads, Note 126 = Next Scene, Note 127 = Panic.",
            ];
            for t in tips {
                ui.add(Label::new(RichText::new(t).size(11.5).color(pal().text)).wrap());
                ui.add_space(4.0);
            }
            ui.add_space(6.0);
            if ui.add(primary_button("Close")).clicked() {
                close = true;
            }
        });
        if close || modal.should_close() {
            self.midi_guide_open = false;
        }
    }

    fn mixer_tab_contents(&mut self, ui: &mut egui::Ui, state: &DesktopState) {
        Frame::new()
            .fill(pal().panel)
            .stroke(Stroke::new(1.0, pal().line))
            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let has_tracks = !state.tracks.is_empty();
                let track_count = state.tracks.len();
                let mut stop_all_clicked = false;
                let can_mix = self.can_mix();
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if has_tracks {
                            let stop_all = Button::new(
                                RichText::new("STOP ALL")
                                    .size(10.5)
                                    .strong()
                                    .color(RED_SOFT),
                            )
                            .fill(RED_BG_DEEP)
                            .stroke(Stroke::new(1.0, RED_BORDER_STRONG))
                            .min_size(Vec2::new(0.0, 28.0));
                            if ui.add_enabled(can_mix, stop_all).clicked() {
                                stop_all_clicked = true;
                            }
                        }
                        ui.label(
                            RichText::new(format!("{track_count} live"))
                                .size(11.0)
                                .strong()
                                .color(pal().amber),
                        );
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(
                                Label::new(
                                    RichText::new("NOW PLAYING")
                                        .size(11.0)
                                        .strong()
                                        .color(pal().dim),
                                )
                                .truncate(),
                            );
                        });
                    });
                });
                if stop_all_clicked {
                    self.send(MixerCommand::StopAll);
                }
            });
        ui.add_space(10.0);

        if state.tracks.is_empty() {
            empty_box(
                ui,
                "Nothing playing.",
                "Trigger sounds from Pads & Scenes or from your laptop.",
            );
        } else {
            for track in &state.tracks {
                self.track_card(ui, track);
                ui.add_space(8.0);
            }
        }
    }
}

impl eframe::App for MixerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drain();

        let desired_theme = if self.theme_sync_laptop {
            self.state
                .as_ref()
                .and_then(|s| s.theme.clone())
                .unwrap_or_else(|| self.local_theme.clone())
        } else {
            self.local_theme.clone()
        };
        if self.applied_theme.as_ref() != Some(&desired_theme) {
            self.applied_theme = Some(desired_theme.clone());
            apply_theme_config(&ctx, &desired_theme);
        }

        if let Some(state) = self.state.clone() {
            let (vol_up, vol_down) = ctx.input(|i| {
                (
                    i.key_pressed(egui::Key::AudioVolumeUp),
                    i.key_pressed(egui::Key::AudioVolumeDown),
                )
            });
            match self.volume_mode {
                VolumeKeyMode::MasterGain => {
                    if vol_up && self.can_mix() {
                        let next = (state.master + 0.05).clamp(0.0, 1.0);
                        self.send(MixerCommand::Master { value: next });
                    } else if vol_down && self.can_mix() {
                        let next = (state.master - 0.05).clamp(0.0, 1.0);
                        self.send(MixerCommand::Master { value: next });
                    }
                }
                VolumeKeyMode::SceneCue => {
                    if vol_up && self.can_trigger() {
                        self.send(MixerCommand::NextScene);
                    } else if vol_down && self.can_trigger() {
                        self.send(MixerCommand::PrevScene);
                    }
                }
                VolumeKeyMode::SystemAudio => {}
            }
        }

        self.mobile_midi_guide_modal(&ctx);
        self.android_theme_modal(&ctx);

        egui::CentralPanel::default()
            .frame(Frame::new().fill(pal().bg).inner_margin(Margin::symmetric(12, 18)))
            .show(ui, |ui| {
                let landscape = ui.available_width() >= 680.0;
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.top_bar(ui);
                        ui.add_space(10.0);
                        self.update_banner(ui);
                        if self.update_downloading
                            || self.update_error.is_some()
                            || (!self.update_dismissed
                                && (self.update_check.as_ref().is_some_and(|c| c.update_available)
                                    || self.laptop_apk_update().is_some()))
                        {
                            ui.add_space(10.0);
                        }
                        self.connection_panel(ui);
                        ui.add_space(10.0);

                        let state = self.state.clone();
                        match state {
                            Some(state) => {
                                self.master_panel(ui, &state);
                                ui.add_space(10.0);
                                self.cue_transport_bar(ui, &state);
                                ui.add_space(10.0);

                                if landscape {
                                    ui.columns(2, |cols| {
                                        cols[0].vertical(|ui| {
                                            self.mixer_tab_contents(ui, &state);
                                        });
                                        cols[1].vertical(|ui| {
                                            self.pads_tab(ui, &state);
                                        });
                                    });
                                } else {
                                    self.tab_bar(ui, state.tracks.len());
                                    ui.add_space(10.0);

                                    match self.tab {
                                        PhoneTab::Mixer => self.mixer_tab_contents(ui, &state),
                                        PhoneTab::Pads => self.pads_tab(ui, &state),
                                    }
                                }
                            }
                            None => {
                                empty_box(
                                    ui,
                                    "Waiting for the desktop",
                                    "Connect to the same Wi-Fi (or plug in a USB cable with USB enabled). Soundy finds it automatically, or enter the Pair phone address.",
                                );
                            }
                        }

                        if let Some((msg, at)) = &self.toast {
                            let elapsed = at.elapsed().as_secs_f32();
                            if elapsed < 4.0 {
                                let alpha = if elapsed < 0.16 {
                                    (elapsed / 0.16).clamp(0.0, 1.0)
                                } else if elapsed > 3.6 {
                                    ((4.0 - elapsed) / 0.4).clamp(0.0, 1.0)
                                } else {
                                    1.0
                                };
                                ui.add_space(10.0);
                                Frame::new()
                                    .fill(RED_BG_DEEP.gamma_multiply(alpha))
                                    .stroke(Stroke::new(1.0, RED_BORDER_STRONG.gamma_multiply(alpha)))
                                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                                    .inner_margin(Margin::symmetric(12, 8))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.add(
                                            Label::new(
                                                RichText::new(msg).size(11.5).color(RED_SOFT.gamma_multiply(alpha)),
                                            )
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
            80
        } else {
            400
        };
        ctx.request_repaint_after(Duration::from_millis(refresh_ms));
    }
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.001 {
        return a;
    }
    if t >= 0.999 {
        return b;
    }
    let mix = |x: u8, y: u8| -> u8 { ((x as f32) + ((y as f32) - (x as f32)) * t).round().clamp(0.0, 255.0) as u8 };
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

fn vu_meter_bar(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    width: f32,
    height: f32,
    peak: f32,
    clipping: bool,
) {
    let w = width.max(40.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, height), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, CornerRadius::same(3), pal().input_bg);
    let raw_norm = (peak / 1.1).clamp(0.0, 1.0);
    let meter_id = ui.scope_id().with(("mob_vu", id_salt));
    let norm = ui.ctx().animate_value_with_time(meter_id, raw_norm, 0.08).clamp(0.0, 1.0);
    if norm > 0.01 {
        let fill_w = (rect.width() * norm).max(3.0);
        let fill = egui::Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        let col = if clipping || peak >= 0.96 {
            RED
        } else if norm >= 0.65 {
            pal().amber
        } else {
            GREEN
        };
        painter.rect_filled(fill, CornerRadius::same(3), col);
    }
}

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
    let (rect, mut response) =
        ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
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
    let track_rect =
        egui::Rect::from_center_size(rect.center(), Vec2::new(rect.width(), track_h));
    let painter = ui.painter().with_clip_rect(rect);

    painter.rect_filled(track_rect, CornerRadius::same(11), pal().input_bg);
    painter.rect_stroke(
        track_rect,
        CornerRadius::same(11),
        Stroke::new(1.0, pal().line),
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
            Stroke::new(1.5, pal().line2),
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
        if active { pal().btn_hover } else { pal().btn_active },
    );
    painter.rect_stroke(
        thumb_rect,
        CornerRadius::same(9),
        Stroke::new(
            if active { 1.8 } else { 1.2 },
            if active { pal().amber } else { pal().line_hover },
        ),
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
            Stroke::new(1.2, pal().dim2),
        );
    }

    response
}

fn split_header_row(ui: &mut egui::Ui, left: RichText, right: impl FnOnce(&mut egui::Ui)) {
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
        .fill(pal().panel)
        .stroke(Stroke::new(1.0, pal().line))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add(Label::new(RichText::new(title).size(15.0).strong().color(pal().text)).wrap());
                ui.add_space(6.0);
                ui.add(Label::new(RichText::new(body).size(12.0).color(pal().dim)).wrap());
            });
        });
}

fn brand_logo(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(8), pal().amber);
    let bars = [
        (7.0, 10.0, 3.0, 8.0),
        (12.5, 6.0, 3.0, 16.0),
        (18.0, 12.0, 3.0, 6.0),
    ];
    for (x, y, w, h) in bars {
        painter.rect_filled(
            egui::Rect::from_min_size(rect.min + Vec2::new(x, y), Vec2::new(w, h)),
            CornerRadius::same(1),
            pal().amber_dark,
        );
    }
}

fn status_pill(ui: &mut egui::Ui, dot_color: Color32, text: &str) {
    Frame::new()
        .fill(pal().panel)
        .stroke(Stroke::new(1.0, pal().line))
        .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
        .inner_margin(Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 3.5, dot_color);
                ui.add(Label::new(
                    RichText::new(text).size(11.0).strong().color(dot_color),
                ));
            });
        });
}

fn amber_chip(ui: &mut egui::Ui, text: &str) {
    let max_w = ui.available_width().max(24.0);
    Frame::new()
        .fill(pal().amber_chip_bg)
        .stroke(Stroke::new(1.0, pal().amber_chip_border))
        .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.set_max_width((max_w - 18.0).max(20.0));
            ui.add(Label::new(RichText::new(text).size(10.0).strong().color(pal().amber)).truncate());
        });
}

fn shorten(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push_str("...");
    out
}

fn primary_button(text: &str) -> Button<'static> {
    Button::new(
        RichText::new(text.to_string())
            .size(12.5)
            .strong()
            .color(pal().amber_dark),
    )
    .fill(pal().amber)
    .stroke(Stroke::NONE)
    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
    .min_size(Vec2::new(0.0, 38.0))
}

fn secondary_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_string()).size(12.5).color(pal().text))
        .fill(pal().btn_bg)
        .stroke(Stroke::new(1.0, pal().line2))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .min_size(Vec2::new(0.0, 38.0))
}

fn small_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_string()).size(11.0).color(pal().text))
        .fill(pal().btn_bg)
        .stroke(Stroke::new(1.0, pal().line2))
        .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
        .min_size(Vec2::new(0.0, 29.0))
}

fn apply_theme_config(ctx: &egui::Context, cfg: &ThemeConfig) {
    let resolved = cfg.resolve();
    set_ui_palette(&resolved);
    let p = pal();
    let radius = CornerRadius::same(theme::RADIUS_CONTROL);
    let mut visuals = if p.is_light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    visuals.panel_fill = p.bg;
    visuals.window_fill = p.panel;
    visuals.window_stroke = Stroke::new(1.0, p.line2);
    visuals.window_corner_radius = CornerRadius::same(theme::RADIUS_PANEL);
    visuals.extreme_bg_color = p.input_bg;
    visuals.faint_bg_color = p.panel2;
    visuals.error_fg_color = RED;
    visuals.warn_fg_color = p.amber;
    visuals.hyperlink_color = p.amber;
    visuals.selection.bg_fill = p.accent_selection;
    visuals.selection.stroke = Stroke::new(1.0, p.amber);

    visuals.widgets.noninteractive.bg_fill = p.panel;
    visuals.widgets.noninteractive.weak_bg_fill = p.panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.line);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.noninteractive.corner_radius = radius;

    let inactive_stroke = if cfg.preset == ThemePreset::HighContrastStage && cfg.custom_panel.is_none() {
        Stroke::new(1.5, p.amber)
    } else {
        Stroke::new(1.0, p.line2)
    };
    visuals.widgets.inactive.bg_fill = p.btn_bg;
    visuals.widgets.inactive.weak_bg_fill = p.btn_bg;
    visuals.widgets.inactive.bg_stroke = inactive_stroke;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.inactive.corner_radius = radius;

    visuals.widgets.hovered.bg_fill = p.btn_hover;
    visuals.widgets.hovered.weak_bg_fill = p.btn_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.line_hover);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.hovered.corner_radius = radius;

    visuals.widgets.active.bg_fill = p.btn_active;
    visuals.widgets.active.weak_bg_fill = p.btn_active;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, p.amber);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.active.corner_radius = radius;

    ctx.set_visuals(visuals);
}

fn configure_style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "material_icons_round".to_owned(),
        egui::FontData::from_static(icons::MATERIAL_ICONS_ROUND_OTF).into(),
    );
    if let Some(prop) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        prop.push("material_icons_round".to_owned());
    }
    if let Some(mono) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
        mono.push("material_icons_round".to_owned());
    }
    ctx.set_fonts(fonts);

    apply_theme_config(ctx, &ThemeConfig::default());
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(12.0, 8.0);
        style.spacing.interact_size.y = 26.0;
    });
}
