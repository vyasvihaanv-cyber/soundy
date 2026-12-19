//! Pure-Rust JNI Classic Bluetooth RFCOMM/SPP client for `soundy-android`
//! (no Java classes / no `classes.dex`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use soundy_core::bt_proto::{BtDeviceInfo, BtMessage};
use soundy_core::MixerCommand;
use tokio::sync::mpsc::{self, UnboundedSender};

use crate::net::NetEvent;

#[derive(Clone)]
pub enum BtOutCmd {
    Send(BtMessage),
    Close,
}

#[derive(Clone)]
pub struct BtSessionHandle {
    tx: UnboundedSender<BtOutCmd>,
    cancelled: Arc<AtomicBool>,
}

impl BtSessionHandle {
    pub fn send_command(&self, command: MixerCommand) {
        let _ = self.tx.send(BtOutCmd::Send(BtMessage::Command { command }));
    }

    pub fn send_hello(&self, pin: Option<String>) {
        let _ = self.tx.send(BtOutCmd::Send(BtMessage::Hello {
            app: "soundy-android".to_string(),
            pin: pin.filter(|p| !p.trim().is_empty()),
        }));
    }

    pub fn request_sync(&self) {
        let _ = self.tx.send(BtOutCmd::Send(BtMessage::RequestSync));
    }

    pub fn close(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        let _ = self.tx.send(BtOutCmd::Close);
    }
}

pub fn list_paired_devices() -> Result<Vec<BtDeviceInfo>, String> {
    #[cfg(target_os = "android")]
    {
        android_bt::list_paired_devices()
    }
    #[cfg(not(target_os = "android"))]
    {
        Err("Bluetooth scanning runs on Android devices only.".to_string())
    }
}

pub fn open_bluetooth_settings() -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        android_bt::open_bluetooth_settings()
    }
    #[cfg(not(target_os = "android"))]
    {
        Ok(())
    }
}

pub fn spawn_bt_session(
    address: String,
    label: String,
    pin: String,
    inner_tx: UnboundedSender<NetEvent>,
) -> BtSessionHandle {
    #[cfg(target_os = "android")]
    {
        let (tx, rx) = mpsc::unbounded_channel::<BtOutCmd>();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel_flag = cancelled.clone();
        std::thread::Builder::new()
            .name("soundy-android-bt".to_string())
            .spawn(move || {
                android_bt::run_session(address, label, pin, rx, inner_tx, cancel_flag);
            })
            .ok();
        BtSessionHandle { tx, cancelled }
    }
    #[cfg(not(target_os = "android"))]
    {
        use crate::net::ConnStatus;
        let (tx, mut rx) = mpsc::unbounded_channel::<BtOutCmd>();
        let cancelled = Arc::new(AtomicBool::new(false));
        let _ = (address, label, pin);
        let _ = inner_tx.send(NetEvent::Status(ConnStatus::Error(
            "Bluetooth RFCOMM client runs on Android devices only.".into(),
        )));
        tokio::spawn(async move {
            while let Some(cmd) = rx.recv().await {
                if matches!(cmd, BtOutCmd::Close) {
                    break;
                }
            }
        });
        BtSessionHandle { tx, cancelled }
    }
}

#[cfg(target_os = "android")]
mod android_bt {
    use std::mem::ManuallyDrop;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use jni::objects::{Global, JObject, JString, JValue};
    use jni::{jni_sig, jni_str, Env, JavaVM};
    use soundy_core::bt_proto::{decode_bt_line, encode_bt_line, BtDeviceInfo, BtMessage, BT_MAX_LINE_BYTES, SOUNDY_BT_UUID_STR};
    use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

    use super::BtOutCmd;
    use crate::net::{ConnStatus, NetEvent};

    struct JniMsg(String);

    impl From<jni::errors::Error> for JniMsg {
        fn from(err: jni::errors::Error) -> Self {
            Self(format!("Android Bluetooth call failed: {err}"))
        }
    }

    fn vm_and_ctx() -> Result<(JavaVM, *mut std::ffi::c_void), String> {
        let ctx = ndk_context::android_context();
        if ctx.vm().is_null() || ctx.context().is_null() {
            return Err("Android context not ready.".to_string());
        }
        let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) };
        Ok((vm, ctx.context()))
    }

    unsafe fn borrow_act<'local>(
        env: &Env<'local>,
        raw: *mut std::ffi::c_void,
    ) -> ManuallyDrop<JObject<'local>> {
        ManuallyDrop::new(JObject::from_raw(env, raw as jni::sys::jobject))
    }

    fn jstr_to_string(env: &mut Env<'_>, obj: &JObject<'_>) -> Result<String, JniMsg> {
        if obj.is_null() {
            return Ok(String::new());
        }
        let s = env.as_cast::<JString>(obj)?;
        let text = s.mutf8_chars(env)?.to_str().into_owned();
        Ok(text)
    }

    fn ensure_bt_permission(env: &mut Env<'_>, act: &JObject<'_>) -> Result<bool, JniMsg> {
        let sdk = env
            .get_static_field(jni_str!("android/os/Build$VERSION"), jni_str!("SDK_INT"), jni_sig!("I"))?
            .i()?;
        if sdk < 31 {
            return Ok(true);
        }
        let perm_connect = env.new_string("android.permission.BLUETOOTH_CONNECT")?;
        let status = env
            .call_method(
                act,
                jni_str!("checkSelfPermission"),
                jni_sig!("(Ljava/lang/String;)I"),
                &[JValue::Object(&perm_connect)],
            )?
            .i()?;
        if status == 0 {
            return Ok(true);
        }
        let perm_scan = env.new_string("android.permission.BLUETOOTH_SCAN")?;
        let arr = env.new_object_array(2, jni_str!("java/lang/String"), JObject::null())?;
        arr.set_element(env, 0, &*perm_connect)?;
        arr.set_element(env, 1, &*perm_scan)?;
        env.call_method(
            act,
            jni_str!("requestPermissions"),
            jni_sig!("([Ljava/lang/String;I)V"),
            &[JValue::Object(&arr), JValue::Int(1001)],
        )?;
        Ok(false)
    }

    pub fn open_bluetooth_settings() -> Result<(), String> {
        let (vm, raw_ctx) = vm_and_ctx()?;
        vm.attach_current_thread(|env| -> Result<(), JniMsg> {
            let act = unsafe { borrow_act(env, raw_ctx) };
            let action = env.new_string("android.settings.BLUETOOTH_SETTINGS")?;
            let intent = env.new_object(
                jni_str!("android/content/Intent"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&action)],
            )?;
            env.call_method(
                &intent,
                jni_str!("addFlags"),
                jni_sig!("(I)Landroid/content/Intent;"),
                &[JValue::Int(0x1000_0000)],
            )?;
            env.call_method(
                &*act,
                jni_str!("startActivity"),
                jni_sig!("(Landroid/content/Intent;)V"),
                &[JValue::Object(&intent)],
            )?;
            Ok(())
        })
        .map_err(|e| e.0)
    }

    pub fn list_paired_devices() -> Result<Vec<BtDeviceInfo>, String> {
        let (vm, raw_ctx) = vm_and_ctx()?;
        vm.attach_current_thread(|env| -> Result<Vec<BtDeviceInfo>, JniMsg> {
            let act = unsafe { borrow_act(env, raw_ctx) };
            if !ensure_bt_permission(env, &act)? {
                return Err(JniMsg(
                    "Allow 'Nearby devices' permission in the popup, then tap Bluetooth again."
                        .to_string(),
                ));
            }

            let adapter = env
                .call_static_method(
                    jni_str!("android/bluetooth/BluetoothAdapter"),
                    jni_str!("getDefaultAdapter"),
                    jni_sig!("()Landroid/bluetooth/BluetoothAdapter;"),
                    &[],
                )?
                .l()?;
            if adapter.is_null() {
                return Err(JniMsg("No Bluetooth adapter on this device.".to_string()));
            }
            let enabled = env
                .call_method(&adapter, jni_str!("isEnabled"), jni_sig!("()Z"), &[])?
                .z()?;
            if !enabled {
                let action = env.new_string("android.bluetooth.adapter.action.REQUEST_ENABLE")?;
                let intent = env.new_object(
                    jni_str!("android/content/Intent"),
                    jni_sig!("(Ljava/lang/String;)V"),
                    &[JValue::Object(&action)],
                )?;
                let _ = env.call_method(
                    &*act,
                    jni_str!("startActivity"),
                    jni_sig!("(Landroid/content/Intent;)V"),
                    &[JValue::Object(&intent)],
                );
                return Err(JniMsg("Turn on Bluetooth, then tap Bluetooth again.".to_string()));
            }

            let bonded = env
                .call_method(&adapter, jni_str!("getBondedDevices"), jni_sig!("()Ljava/util/Set;"), &[])?
                .l()?;
            if bonded.is_null() {
                return Ok(Vec::new());
            }
            let iter = env
                .call_method(&bonded, jni_str!("iterator"), jni_sig!("()Ljava/util/Iterator;"), &[])?
                .l()?;

            let mut out = Vec::new();
            loop {
                let has_next = env
                    .call_method(&iter, jni_str!("hasNext"), jni_sig!("()Z"), &[])?
                    .z()?;
                if !has_next {
                    break;
                }
                let dev = env
                    .call_method(&iter, jni_str!("next"), jni_sig!("()Ljava/lang/Object;"), &[])?
                    .l()?;
                if dev.is_null() {
                    continue;
                }
                let addr_obj = env
                    .call_method(&dev, jni_str!("getAddress"), jni_sig!("()Ljava/lang/String;"), &[])?
                    .l()?;
                let name_obj = env
                    .call_method(&dev, jni_str!("getName"), jni_sig!("()Ljava/lang/String;"), &[])?
                    .l()?;
                let address = jstr_to_string(env, &addr_obj)?;
                let name_raw = jstr_to_string(env, &name_obj)?;
                let name = if name_raw.trim().is_empty() {
                    address.clone()
                } else {
                    name_raw
                };
                if !address.is_empty() {
                    out.push(BtDeviceInfo {
                        name,
                        address,
                        connected: false,
                    });
                }
            }
            out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            Ok(out)
        })
        .map_err(|e| e.0)
    }

    fn connect_socket(vm: &JavaVM, address: &str, secure: bool) -> Result<Global<JObject<'static>>, String> {
        vm.attach_current_thread(|env| -> Result<Global<JObject<'static>>, JniMsg> {
            let adapter = env
                .call_static_method(
                    jni_str!("android/bluetooth/BluetoothAdapter"),
                    jni_str!("getDefaultAdapter"),
                    jni_sig!("()Landroid/bluetooth/BluetoothAdapter;"),
                    &[],
                )?
                .l()?;
            if adapter.is_null() {
                return Err(JniMsg("Bluetooth adapter unavailable.".to_string()));
            }
            let _ = env.call_method(&adapter, jni_str!("cancelDiscovery"), jni_sig!("()Z"), &[]);

            let addr_str = env.new_string(address)?;
            let dev = env
                .call_method(
                    &adapter,
                    jni_str!("getRemoteDevice"),
                    jni_sig!("(Ljava/lang/String;)Landroid/bluetooth/BluetoothDevice;"),
                    &[JValue::Object(&addr_str)],
                )?
                .l()?;
            let uuid_str = env.new_string(SOUNDY_BT_UUID_STR)?;
            let uuid = env
                .call_static_method(
                    jni_str!("java/util/UUID"),
                    jni_str!("fromString"),
                    jni_sig!("(Ljava/lang/String;)Ljava/util/UUID;"),
                    &[JValue::Object(&uuid_str)],
                )?
                .l()?;
            let method = if secure {
                jni_str!("createRfcommSocketToServiceRecord")
            } else {
                jni_str!("createInsecureRfcommSocketToServiceRecord")
            };
            let sock = env
                .call_method(
                    &dev,
                    method,
                    jni_sig!("(Ljava/util/UUID;)Landroid/bluetooth/BluetoothSocket;"),
                    &[JValue::Object(&uuid)],
                )?
                .l()?;
            if sock.is_null() {
                return Err(JniMsg("Could not create RFCOMM socket.".to_string()));
            }
            if let Err(err) = env.call_method(&sock, jni_str!("connect"), jni_sig!("()V"), &[]) {
                let _ = env.call_method(&sock, jni_str!("close"), jni_sig!("()V"), &[]);
                return Err(err.into());
            }
            Ok(env.new_global_ref(sock)?)
        })
        .map_err(|e| e.0)
    }

    pub fn run_session(
        address: String,
        label: String,
        pin: String,
        mut rx: UnboundedReceiver<BtOutCmd>,
        inner_tx: UnboundedSender<NetEvent>,
        cancelled: Arc<AtomicBool>,
    ) {
        let Ok((vm, _)) = vm_and_ctx() else {
            if !cancelled.load(Ordering::Relaxed) {
                let _ = inner_tx.send(NetEvent::Status(ConnStatus::Error(
                    "Android Bluetooth context not ready.".into(),
                )));
            }
            return;
        };

        let sock_global = match connect_socket(&vm, &address, true)
            .or_else(|_| connect_socket(&vm, &address, false))
        {
            Ok(s) => s,
            Err(_) => {
                if !cancelled.load(Ordering::Relaxed) {
                    let _ = inner_tx.send(NetEvent::Status(ConnStatus::Error(format!(
                        "Could not reach \"{label}\" over Bluetooth. Make sure Soundy Desktop is open and Bluetooth is paired."
                    ))));
                }
                return;
            }
        };
        if cancelled.load(Ordering::Relaxed) {
            let _ = vm.attach_current_thread(|env| -> Result<(), JniMsg> {
                let _ = env.call_method(sock_global.as_obj(), jni_str!("close"), jni_sig!("()V"), &[]);
                Ok(())
            });
            return;
        }

        let sock_shared = Arc::new(sock_global);
        let streams = vm.attach_current_thread(|env| -> Result<(Global<JObject<'static>>, Global<JObject<'static>>), JniMsg> {
            let ins = env
                .call_method(
                    sock_shared.as_obj(),
                    jni_str!("getInputStream"),
                    jni_sig!("()Ljava/io/InputStream;"),
                    &[],
                )?
                .l()?;
            let outs = env
                .call_method(
                    sock_shared.as_obj(),
                    jni_str!("getOutputStream"),
                    jni_sig!("()Ljava/io/OutputStream;"),
                    &[],
                )?
                .l()?;
            Ok((env.new_global_ref(ins)?, env.new_global_ref(outs)?))
        });

        let (in_stream, out_stream) = match streams {
            Ok(pair) => pair,
            Err(err) => {
                let _ = inner_tx.send(NetEvent::Status(ConnStatus::Error(err.0)));
                return;
            }
        };

        let closed = Arc::new(AtomicBool::new(false));
        let closed_w = closed.clone();
        let vm_w = vm.clone();
        let sock_w = Arc::clone(&sock_shared);
        let (write_tx, write_rx) = std::sync::mpsc::channel::<BtOutCmd>();

        // Bridge tokio UnboundedReceiver -> std::sync::mpsc inside a tiny blocking forwarder or poll directly:
        std::thread::Builder::new()
            .name("soundy-bt-writer".to_string())
            .spawn(move || {
                while let Ok(cmd) = write_rx.recv() {
                    match cmd {
                        BtOutCmd::Close => {
                            closed_w.store(true, Ordering::Relaxed);
                            let _ = vm_w.attach_current_thread(|env| -> jni::errors::Result<()> {
                                let _ = env.call_method(sock_w.as_obj(), jni_str!("close"), jni_sig!("()V"), &[]);
                                Ok(())
                            });
                            break;
                        }
                        BtOutCmd::Send(msg) => {
                            let Some(line) = encode_bt_line(&msg) else {
                                continue;
                            };
                            let bytes = line.into_bytes();
                            let i8_bytes: Vec<i8> = bytes.iter().map(|&b| b as i8).collect();
                            let ok = vm_w
                                .attach_current_thread(|env| -> jni::errors::Result<()> {
                                    let jarr = env.new_byte_array(i8_bytes.len())?;
                                    jarr.set_region(env, 0, &i8_bytes)?;
                                    env.call_method(
                                        out_stream.as_obj(),
                                        jni_str!("write"),
                                        jni_sig!("([B)V"),
                                        &[JValue::Object(&jarr)],
                                    )?;
                                    env.call_method(out_stream.as_obj(), jni_str!("flush"), jni_sig!("()V"), &[])?;
                                    Ok(())
                                })
                                .is_ok();
                            if !ok {
                                break;
                            }
                        }
                    }
                }
            })
            .ok();

        // Drain tokio cmd receiver into writer thread on a plain OS thread:
        let write_tx_bridge = write_tx.clone();
        let closed_b = closed.clone();
        std::thread::Builder::new()
            .name("soundy-bt-bridge".to_string())
            .spawn(move || {
                while let Some(cmd) = rx.blocking_recv() {
                    let is_close = matches!(cmd, BtOutCmd::Close);
                    if write_tx_bridge.send(cmd).is_err() || is_close {
                        break;
                    }
                }
                if !closed_b.load(Ordering::Relaxed) {
                    let _ = write_tx_bridge.send(BtOutCmd::Close);
                }
            })
            .ok();

        // Initial Hello handshake
        let _ = write_tx.send(BtOutCmd::Send(BtMessage::Hello {
            app: "soundy-android".to_string(),
            pin: if pin.trim().is_empty() { None } else { Some(pin.trim().to_string()) },
        }));

        // Reader loop
        let bt_url = format!("bt://{label}");
        let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
            let mut rx_buf: Vec<u8> = Vec::with_capacity(4096);
            let jarr = env.new_byte_array(4096)?;
            let mut chunk = [0i8; 4096];

            while !closed.load(Ordering::Relaxed) {
                let read = match env.call_method(
                    in_stream.as_obj(),
                    jni_str!("read"),
                    jni_sig!("([B)I"),
                    &[JValue::Object(&jarr)],
                ) {
                    Ok(v) => v.i().unwrap_or(-1),
                    Err(_) => -1,
                };
                if read <= 0 {
                    break;
                }
                let count = (read as usize).min(4096);
                if jarr.get_region(env, 0, &mut chunk[..count]).is_err() {
                    break;
                }
                if rx_buf.len() + count > BT_MAX_LINE_BYTES {
                    break;
                }
                rx_buf.extend(chunk[..count].iter().map(|&b| b as u8));

                while let Some(pos) = rx_buf.iter().position(|&b| b == b'\n') {
                    let line_bytes: Vec<u8> = rx_buf.drain(..=pos).collect();
                    let line = String::from_utf8_lossy(&line_bytes);
                    let Some(msg) = decode_bt_line(&line) else {
                        continue;
                    };
                    match msg {
                        BtMessage::Welcome {
                            ok,
                            pin_required,
                            error,
                            info,
                            library,
                            track_config,
                        } => {
                            if !ok || pin_required {
                                let _ = inner_tx.send(NetEvent::PinRequired(true));
                                let _ = inner_tx.send(NetEvent::Status(ConnStatus::PinRequired));
                                if let Some(e) = error {
                                    let _ = inner_tx.send(NetEvent::Toast(e));
                                }
                            } else {
                                let _ = inner_tx.send(NetEvent::Status(ConnStatus::Connected(bt_url.clone())));
                                if let Some(i) = info {
                                    let _ = inner_tx.send(NetEvent::Info(i));
                                }
                                if let Some(lib) = library {
                                    let _ = inner_tx.send(NetEvent::Library(lib));
                                }
                                if let Some(cfg) = track_config {
                                    let _ = inner_tx.send(NetEvent::TrackConfig(cfg));
                                }
                            }
                        }
                        BtMessage::Sync {
                            info,
                            library,
                            track_config,
                        } => {
                            let _ = inner_tx.send(NetEvent::Info(info));
                            let _ = inner_tx.send(NetEvent::Library(library));
                            let _ = inner_tx.send(NetEvent::TrackConfig(track_config));
                        }
                        BtMessage::State {
                            state,
                            mixers,
                            desktops,
                        } => {
                            let _ = inner_tx.send(NetEvent::Clients { mixers, desktops });
                            let _ = inner_tx.send(NetEvent::State(Some(state)));
                        }
                        BtMessage::Pong => {}
                        _ => {}
                    }
                }
            }
            Ok(())
        });

        let _ = write_tx.send(BtOutCmd::Close);
        if !closed.load(Ordering::Relaxed) {
            let _ = inner_tx.send(NetEvent::Status(ConnStatus::Error(
                "Bluetooth connection closed. Tap Bluetooth to reconnect.".into(),
            )));
            let _ = inner_tx.send(NetEvent::State(None));
        }
    }
}
