//! Native Classic Bluetooth RFCOMM/SPP server for `soundy-desktop`
//! (Win32 Winsock `AF_BTH` on Windows, clean no-op stub on other desktop targets).
//!
//! Advertises Soundy's RFCOMM service (`SOUNDY_BT_UUID_U128`) so paired Android
//! phones running `Soundy Mixer` can connect directly over Bluetooth with zero
//! Wi-Fi network, zero hotspot/tethering, and zero USB cable.

use std::sync::mpsc::{self, Receiver, Sender};

use soundy_core::bt_proto::{BtDeviceInfo, BtMessage, BtStatusSummary};
use soundy_core::{
    DesktopState, InfoResponse, LibraryResponse, MixerCommand, MixerPermission, TrackConfig,
};

pub struct BtSyncSnapshot {
    pub info: InfoResponse,
    pub library: LibraryResponse,
    pub track_config: TrackConfig,
    pub pin: String,
    pub permission: MixerPermission,
}

pub enum BtCommand {
    Sync(BtSyncSnapshot),
    SendState {
        state: DesktopState,
        ws_mixers: usize,
        desktops: usize,
    },
    Rescan,
    Shutdown,
}

pub enum BtEvent {
    Status(BtStatusSummary),
    Command(MixerCommand),
}

pub struct BtHandle {
    tx: Sender<BtCommand>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl BtHandle {
    pub fn spawn() -> (Self, Receiver<BtEvent>) {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("soundy-bt".to_string())
            .spawn(move || run_bt(cmd_rx, ev_tx))
            .ok();
        (Self { tx: cmd_tx, thread }, ev_rx)
    }

    pub fn sync_snapshot(&self, snap: BtSyncSnapshot) {
        let _ = self.tx.send(BtCommand::Sync(snap));
    }

    pub fn send_state(&self, state: DesktopState, ws_mixers: usize, desktops: usize) {
        let _ = self.tx.send(BtCommand::SendState {
            state,
            ws_mixers,
            desktops,
        });
    }

    pub fn rescan(&self) {
        let _ = self.tx.send(BtCommand::Rescan);
    }

    pub fn shutdown(&mut self) {
        let _ = self.tx.send(BtCommand::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for BtHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn command_allowed(permission: MixerPermission, cmd: &MixerCommand) -> bool {
    match permission {
        MixerPermission::Full => true,
        MixerPermission::ReadOnly => false,
        MixerPermission::MixerOnly => matches!(
            cmd,
            MixerCommand::Gain { .. }
                | MixerCommand::Mute { .. }
                | MixerCommand::Loop { .. }
                | MixerCommand::Seek { .. }
                | MixerCommand::Stop { .. }
                | MixerCommand::FadeOut { .. }
                | MixerCommand::Master { .. }
                | MixerCommand::MasterMute { .. }
                | MixerCommand::StopAll
        ),
    }
}

#[cfg(not(target_os = "windows"))]
fn run_bt(cmd_rx: Receiver<BtCommand>, ev_tx: Sender<BtEvent>) {
    let _ = ev_tx.send(BtEvent::Status(BtStatusSummary {
        note: Some("Classic Bluetooth RFCOMM server runs on Windows".to_string()),
        ..Default::default()
    }));
    while let Ok(cmd) = cmd_rx.recv() {
        if matches!(cmd, BtCommand::Shutdown) {
            break;
        }
    }
}

#[cfg(target_os = "windows")]
fn run_bt(cmd_rx: Receiver<BtCommand>, ev_tx: Sender<BtEvent>) {
    win_bt::worker(cmd_rx, ev_tx);
}

#[cfg(target_os = "windows")]
mod win_bt {
    use super::*;
    use std::io::Write;
    use std::time::{Duration, Instant};

    use soundy_core::bt_proto::{decode_bt_line, encode_bt_line, BT_MAX_LINE_BYTES, SOUNDY_BT_UUID_U128};
    use windows::Win32::Devices::Bluetooth::{
        BluetoothFindDeviceClose, BluetoothFindFirstDevice, BluetoothFindFirstRadio,
        BluetoothFindNextDevice, BluetoothFindRadioClose, BluetoothGetRadioInfo,
        AF_BTH, BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS,
        BLUETOOTH_FIND_RADIO_PARAMS, BLUETOOTH_RADIO_INFO, BTHPROTO_RFCOMM, NS_BTH, SOCKADDR_BTH,
    };
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Networking::WinSock::{
        accept, bind, closesocket, getsockname, ioctlsocket, listen, recv, send, socket,
        WSACleanup, WSASetServiceW, WSAStartup, CSADDR_INFO, FIONBIO, INVALID_SOCKET,
        RNRSERVICE_DELETE, RNRSERVICE_REGISTER, SEND_RECV_FLAGS, SOCKADDR, SOCKET,
        SOCKET_ADDRESS, SOCK_STREAM, WSADATA, WSAQUERYSETW,
    };
    use windows::core::{GUID, PWSTR};

    const WSAEWOULDBLOCK: i32 = 10035;

    struct BtClient {
        sock: SOCKET,
        authed: bool,
        rx_buf: Vec<u8>,
    }

    struct RfcommListener {
        sock: SOCKET,
        channel: u32,
        sa_bth: Box<SOCKADDR_BTH>,
        service_name: Vec<u16>,
        comment: Vec<u16>,
        guid: GUID,
    }

    impl RfcommListener {
        fn open() -> Result<Self, String> {
            unsafe {
                let sock = socket(AF_BTH as i32, SOCK_STREAM, BTHPROTO_RFCOMM as i32)
                    .map_err(|e| format!("Bluetooth socket unavailable: {e}"))?;

                let mut nb: u32 = 1;
                if ioctlsocket(sock, FIONBIO, &mut nb) != 0 {
                    let _ = closesocket(sock);
                    return Err("Could not set Bluetooth listener non-blocking".to_string());
                }

                let addr = SOCKADDR_BTH {
                    addressFamily: AF_BTH,
                    btAddr: 0,
                    serviceClassId: GUID::zeroed(),
                    port: u32::MAX, // BT_PORT_ANY
                };
                let size = std::mem::size_of::<SOCKADDR_BTH>() as i32;
                if bind(sock, (&addr as *const SOCKADDR_BTH).cast::<SOCKADDR>(), size) != 0 {
                    let err = windows::Win32::Networking::WinSock::WSAGetLastError().0;
                    let _ = closesocket(sock);
                    return Err(format!("Bluetooth bind failed (WSA {err})"));
                }

                let mut bound = SOCKADDR_BTH::default();
                let mut bound_len = size;
                if getsockname(
                    sock,
                    (&mut bound as *mut SOCKADDR_BTH).cast::<SOCKADDR>(),
                    &mut bound_len,
                ) != 0
                {
                    let _ = closesocket(sock);
                    return Err("Could not read assigned Bluetooth RFCOMM channel".to_string());
                }

                if listen(sock, 4) != 0 {
                    let err = windows::Win32::Networking::WinSock::WSAGetLastError().0;
                    let _ = closesocket(sock);
                    return Err(format!("Bluetooth listen failed (WSA {err})"));
                }

                let mut service_name: Vec<u16> = "Soundy Mixer".encode_utf16().chain([0]).collect();
                let mut comment: Vec<u16> =
                    "Soundy live audio soundboard & remote mixer".encode_utf16().chain([0]).collect();
                let mut guid = GUID::from_u128(SOUNDY_BT_UUID_U128);
                let mut sa_bth = Box::new(bound);
                let mut cs_addr = CSADDR_INFO {
                    LocalAddr: SOCKET_ADDRESS {
                        lpSockaddr: (&mut *sa_bth as *mut SOCKADDR_BTH).cast::<SOCKADDR>(),
                        iSockaddrLength: bound_len,
                    },
                    RemoteAddr: SOCKET_ADDRESS {
                        lpSockaddr: std::ptr::null_mut(),
                        iSockaddrLength: 0,
                    },
                    iSocketType: SOCK_STREAM.0,
                    iProtocol: BTHPROTO_RFCOMM as i32,
                };
                let query = WSAQUERYSETW {
                    dwSize: std::mem::size_of::<WSAQUERYSETW>() as u32,
                    lpszServiceInstanceName: PWSTR(service_name.as_mut_ptr()),
                    lpServiceClassId: &mut guid,
                    lpszComment: PWSTR(comment.as_mut_ptr()),
                    dwNameSpace: NS_BTH,
                    dwNumberOfCsAddrs: 1,
                    lpcsaBuffer: &mut cs_addr,
                    ..Default::default()
                };
                let reg_rc = WSASetServiceW(&query, RNRSERVICE_REGISTER, 0);
                if reg_rc != 0 {
                    let err = windows::Win32::Networking::WinSock::WSAGetLastError().0;
                    let _ = closesocket(sock);
                    return Err(format!("Bluetooth SDP registration failed (WSA {err})"));
                }

                Ok(Self {
                    sock,
                    channel: sa_bth.port,
                    sa_bth,
                    service_name,
                    comment,
                    guid,
                })
            }
        }
    }

    impl Drop for RfcommListener {
        fn drop(&mut self) {
            unsafe {
                let mut cs_addr = CSADDR_INFO {
                    LocalAddr: SOCKET_ADDRESS {
                        lpSockaddr: (&mut *self.sa_bth as *mut SOCKADDR_BTH).cast::<SOCKADDR>(),
                        iSockaddrLength: std::mem::size_of::<SOCKADDR_BTH>() as i32,
                    },
                    RemoteAddr: SOCKET_ADDRESS {
                        lpSockaddr: std::ptr::null_mut(),
                        iSockaddrLength: 0,
                    },
                    iSocketType: SOCK_STREAM.0,
                    iProtocol: BTHPROTO_RFCOMM as i32,
                };
                let query = WSAQUERYSETW {
                    dwSize: std::mem::size_of::<WSAQUERYSETW>() as u32,
                    lpszServiceInstanceName: PWSTR(self.service_name.as_mut_ptr()),
                    lpServiceClassId: &mut self.guid,
                    lpszComment: PWSTR(self.comment.as_mut_ptr()),
                    dwNameSpace: NS_BTH,
                    dwNumberOfCsAddrs: 1,
                    lpcsaBuffer: &mut cs_addr,
                    ..Default::default()
                };
                let _ = WSASetServiceW(&query, RNRSERVICE_DELETE, 0);
                let _ = closesocket(self.sock);
            }
        }
    }

    fn wide_to_string(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len]).trim().to_string()
    }

    fn fmt_bt_addr(raw: u64) -> String {
        let b = raw.to_be_bytes();
        format!(
            "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
            b[2], b[3], b[4], b[5], b[6], b[7]
        )
    }

    fn probe_radio_and_devices() -> (Option<String>, Vec<BtDeviceInfo>) {
        unsafe {
            let mut radio_name = None;
            let find_params = BLUETOOTH_FIND_RADIO_PARAMS {
                dwSize: std::mem::size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
            };
            let mut h_radio = HANDLE::default();
            if let Ok(h_find) = BluetoothFindFirstRadio(&find_params, &mut h_radio) {
                let mut r_info = BLUETOOTH_RADIO_INFO {
                    dwSize: std::mem::size_of::<BLUETOOTH_RADIO_INFO>() as u32,
                    ..Default::default()
                };
                if BluetoothGetRadioInfo(h_radio, &mut r_info) == 0 {
                    let name = wide_to_string(&r_info.szName);
                    if !name.is_empty() {
                        radio_name = Some(name);
                    }
                }
                let _ = CloseHandle(h_radio);
                let _ = BluetoothFindRadioClose(h_find);
            }

            let mut paired = Vec::new();
            let search = BLUETOOTH_DEVICE_SEARCH_PARAMS {
                dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
                fReturnAuthenticated: true.into(),
                fReturnRemembered: true.into(),
                fReturnUnknown: false.into(),
                fReturnConnected: true.into(),
                fIssueInquiry: false.into(),
                cTimeoutMultiplier: 0,
                hRadio: HANDLE::default(),
            };
            let mut d_info = BLUETOOTH_DEVICE_INFO {
                dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
                ..Default::default()
            };
            if let Ok(h_dev) = BluetoothFindFirstDevice(&search, &mut d_info) {
                loop {
                    let addr = fmt_bt_addr(d_info.Address.Anonymous.ullLong);
                    let name = {
                        let n = wide_to_string(&d_info.szName);
                        if n.is_empty() { addr.clone() } else { n }
                    };
                    paired.push(BtDeviceInfo {
                        name,
                        address: addr,
                        connected: d_info.fConnected.as_bool(),
                    });
                    d_info = BLUETOOTH_DEVICE_INFO {
                        dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
                        ..Default::default()
                    };
                    if BluetoothFindNextDevice(h_dev, &mut d_info).is_err() {
                        break;
                    }
                }
                let _ = BluetoothFindDeviceClose(h_dev);
            }
            (radio_name, paired)
        }
    }

    fn send_msg(sock: SOCKET, msg: &BtMessage) -> bool {
        let Some(line) = encode_bt_line(msg) else {
            return true;
        };
        let bytes = line.as_bytes();
        let mut offset = 0usize;
        let deadline = Instant::now() + Duration::from_millis(250);
        while offset < bytes.len() {
            let n = unsafe { send(sock, &bytes[offset..], SEND_RECV_FLAGS(0)) };
            if n > 0 {
                offset += n as usize;
            } else if n < 0 {
                let err = unsafe { windows::Win32::Networking::WinSock::WSAGetLastError().0 };
                if err == WSAEWOULDBLOCK && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(4));
                    continue;
                }
                return false;
            } else {
                return false;
            }
        }
        true
    }

    pub fn worker(cmd_rx: Receiver<BtCommand>, ev_tx: Sender<BtEvent>) {
        unsafe {
            let mut wsa = WSADATA::default();
            if WSAStartup(0x0202, &mut wsa) != 0 {
                let _ = ev_tx.send(BtEvent::Status(BtStatusSummary {
                    note: Some("Windows Winsock initialization failed".to_string()),
                    ..Default::default()
                }));
                while let Ok(c) = cmd_rx.recv() {
                    if matches!(c, BtCommand::Shutdown) {
                        break;
                    }
                }
                return;
            }
        }

        let mut listener: Option<RfcommListener> = RfcommListener::open().ok();
        let mut clients: Vec<BtClient> = Vec::new();
        let mut snap: Option<BtSyncSnapshot> = None;
        let mut last_probe = Instant::now() - Duration::from_secs(10);
        let mut last_summary: Option<BtStatusSummary> = None;
        let mut last_retry = Instant::now();

        loop {
            let mut want_rescan = false;
            while let Ok(cmd) = cmd_rx.try_recv() {
                match cmd {
                    BtCommand::Shutdown => {
                        for c in clients.drain(..) {
                            unsafe {
                                let _ = closesocket(c.sock);
                            }
                        }
                        drop(listener);
                        unsafe {
                            let _ = WSACleanup();
                        }
                        return;
                    }
                    BtCommand::Rescan => want_rescan = true,
                    BtCommand::Sync(next) => {
                        let lib_or_cfg_changed = snap
                            .as_ref()
                            .map(|prev| {
                                prev.library.tracks.len() != next.library.tracks.len()
                                    || prev.library.scenes != next.library.scenes
                                    || prev.track_config != next.track_config
                                    || prev.info.permission != next.info.permission
                                    || prev.info.pin_required != next.info.pin_required
                            })
                            .unwrap_or(false);
                        let pin_changed = snap
                            .as_ref()
                            .map(|prev| prev.pin != next.pin)
                            .unwrap_or(false);
                        if lib_or_cfg_changed {
                            let sync_msg = BtMessage::Sync {
                                info: next.info.clone(),
                                library: next.library.clone(),
                                track_config: next.track_config.clone(),
                            };
                            clients.retain(|c| !c.authed || send_msg(c.sock, &sync_msg));
                        }
                        if pin_changed && !next.pin.trim().is_empty() {
                            for c in &mut clients {
                                if c.authed {
                                    c.authed = false;
                                    let _ = send_msg(
                                        c.sock,
                                        &BtMessage::Welcome {
                                            ok: false,
                                            pin_required: true,
                                            error: Some("Pairing PIN updated".to_string()),
                                            info: None,
                                            library: None,
                                            track_config: None,
                                        },
                                    );
                                }
                            }
                        }
                        snap = Some(next);
                    }
                    BtCommand::SendState {
                        state,
                        ws_mixers,
                        desktops,
                    } => {
                        let bt_authed = clients.iter().filter(|c| c.authed).count();
                        if bt_authed > 0 {
                            let msg = BtMessage::State {
                                state,
                                mixers: ws_mixers + bt_authed,
                                desktops,
                            };
                            clients.retain(|c| !c.authed || send_msg(c.sock, &msg));
                        }
                    }
                }
            }

            if listener.is_none() && (want_rescan || last_retry.elapsed() >= Duration::from_secs(4)) {
                last_retry = Instant::now();
                listener = RfcommListener::open().ok();
            }

            // Accept any incoming Bluetooth RFCOMM connections (non-blocking).
            if let Some(l) = &listener {
                for _ in 0..4 {
                    match unsafe { accept(l.sock, None, None) } {
                        Ok(sock) if sock != INVALID_SOCKET => {
                            let mut nb: u32 = 1;
                            unsafe {
                                let _ = ioctlsocket(sock, FIONBIO, &mut nb);
                            }
                            clients.push(BtClient {
                                sock,
                                authed: false,
                                rx_buf: Vec::with_capacity(1024),
                            });
                            want_rescan = true;
                        }
                        _ => break,
                    }
                }
            }

            // Poll incoming JSON-line frames from connected phones.
            let mut drop_indices = Vec::new();
            let mut temp = [0u8; 4096];
            for (idx, client) in clients.iter_mut().enumerate() {
                loop {
                    let n = unsafe { recv(client.sock, &mut temp, SEND_RECV_FLAGS(0)) };
                    if n > 0 {
                        let slice = &temp[..n as usize];
                        if client.rx_buf.len() + slice.len() > BT_MAX_LINE_BYTES {
                            drop_indices.push(idx);
                            break;
                        }
                        client.rx_buf.extend_from_slice(slice);
                    } else if n == 0 {
                        drop_indices.push(idx);
                        break;
                    } else {
                        let err = unsafe { windows::Win32::Networking::WinSock::WSAGetLastError().0 };
                        if err != WSAEWOULDBLOCK {
                            drop_indices.push(idx);
                        }
                        break;
                    }
                }

                while let Some(pos) = client.rx_buf.iter().position(|&b| b == b'\n') {
                    let line_bytes: Vec<u8> = client.rx_buf.drain(..=pos).collect();
                    let line = String::from_utf8_lossy(&line_bytes);
                    let Some(msg) = decode_bt_line(&line) else {
                        continue;
                    };
                    match msg {
                        BtMessage::Hello { pin, .. } => {
                            let expected = snap
                                .as_ref()
                                .map(|s| s.pin.trim())
                                .unwrap_or("");
                            let valid = expected.is_empty()
                                || pin.as_deref().map(str::trim) == Some(expected);
                            if !valid {
                                client.authed = false;
                                if !send_msg(
                                    client.sock,
                                    &BtMessage::Welcome {
                                        ok: false,
                                        pin_required: true,
                                        error: Some("Incorrect pairing PIN".to_string()),
                                        info: None,
                                        library: None,
                                        track_config: None,
                                    },
                                ) {
                                    drop_indices.push(idx);
                                    break;
                                }
                            } else {
                                client.authed = true;
                                let welcome = match &snap {
                                    Some(s) => BtMessage::Welcome {
                                        ok: true,
                                        pin_required: false,
                                        error: None,
                                        info: Some(s.info.clone()),
                                        library: Some(s.library.clone()),
                                        track_config: Some(s.track_config.clone()),
                                    },
                                    None => BtMessage::Welcome {
                                        ok: true,
                                        pin_required: false,
                                        error: None,
                                        info: None,
                                        library: None,
                                        track_config: None,
                                    },
                                };
                                if !send_msg(client.sock, &welcome) {
                                    drop_indices.push(idx);
                                    break;
                                }
                                want_rescan = true;
                            }
                        }
                        BtMessage::RequestSync => {
                            if client.authed {
                                if let Some(s) = &snap {
                                    if !send_msg(
                                        client.sock,
                                        &BtMessage::Sync {
                                            info: s.info.clone(),
                                            library: s.library.clone(),
                                            track_config: s.track_config.clone(),
                                        },
                                    ) {
                                        drop_indices.push(idx);
                                        break;
                                    }
                                }
                            }
                        }
                        BtMessage::Command { command } => {
                            if client.authed {
                                let perm = snap
                                    .as_ref()
                                    .map(|s| s.permission)
                                    .unwrap_or(MixerPermission::Full);
                                if command_allowed(perm, &command) {
                                    let _ = ev_tx.send(BtEvent::Command(command));
                                }
                            }
                        }
                        BtMessage::Ping => {
                            let _ = send_msg(client.sock, &BtMessage::Pong);
                        }
                        _ => {}
                    }
                }
            }

            if !drop_indices.is_empty() {
                drop_indices.sort_unstable();
                drop_indices.dedup();
                for idx in drop_indices.into_iter().rev() {
                    if idx < clients.len() {
                        let dead = clients.remove(idx);
                        unsafe {
                            let _ = closesocket(dead.sock);
                        }
                    }
                }
                want_rescan = true;
            }

            if want_rescan || last_probe.elapsed() >= Duration::from_secs(3) {
                last_probe = Instant::now();
                let (radio_name, paired_devices) = probe_radio_and_devices();
                let connected_clients = clients.iter().filter(|c| c.authed).count();
                let channel = listener.as_ref().map(|l| l.channel);
                let radio_ready = listener.is_some();
                let note = if radio_ready {
                    Some(format!(
                        "Bluetooth RFCOMM service \"Soundy Mixer\" active on channel {}. Pair phone once in Windows Bluetooth Settings, then tap Bluetooth in the Android app.",
                        channel.unwrap_or(0)
                    ))
                } else {
                    Some("Windows Bluetooth radio is off or unavailable. Turn on Bluetooth and pair your phone once in Windows Settings.".to_string())
                };
                let summary = BtStatusSummary {
                    radio_ready,
                    radio_name,
                    channel,
                    paired_devices,
                    connected_clients,
                    note: note.clone(),
                };
                if last_summary.as_ref() != Some(&summary) {
                    last_summary = Some(summary.clone());
                    let _ = ev_tx.send(BtEvent::Status(summary));
                }
            }

            let _ = std::io::stdout().flush();
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
