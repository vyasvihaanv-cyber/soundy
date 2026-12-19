//! USB phone connection helper via ADB reverse tunneling (`adb reverse`).
//!
//! Tunneling `tcp:4400 -> tcp:<server_port>` lets `soundy-android` connect over
//! a standard USB cable to `http://127.0.0.1:4400` without Wi-Fi or hotspot
//! configuration. On Windows, subprocesses use `CREATE_NO_WINDOW` so no console
//! prompt flashes.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbDevice {
    pub serial: String,
    pub state: String,
    pub model: String,
    pub reversed: bool,
}

#[derive(Clone, Debug, Default)]
pub struct UsbSnapshot {
    pub adb_path: Option<PathBuf>,
    pub apk_path: Option<PathBuf>,
    pub devices: Vec<UsbDevice>,
    pub error: Option<String>,
}

impl UsbSnapshot {
    pub fn active_count(&self) -> usize {
        self.devices
            .iter()
            .filter(|d| d.state == "device" && d.reversed)
            .count()
    }
}

fn new_command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn run_adb(adb: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut child = new_command(adb)
        .args(args)
        .spawn()
        .map_err(|err| format!("Could not run {}: {err}", adb.display()))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let (out_tx, out_rx) = std::sync::mpsc::channel();
    let (err_tx, err_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stdout_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        let _ = out_tx.send(buf);
    });
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stderr_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        let _ = err_tx.send(buf);
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("adb {:?} timed out after {}s", args, timeout.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("adb {:?} wait error: {err}", args));
            }
        }
    };

    // Bounded wait so background adb daemons holding inherited pipes cannot hang the UI.
    let stdout_bytes = out_rx.recv_timeout(Duration::from_millis(200)).unwrap_or_default();
    let stderr_bytes = err_rx.recv_timeout(Duration::from_millis(120)).unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout_bytes).to_string();
    let stderr = String::from_utf8_lossy(&stderr_bytes).to_string();
    if status.success() {
        Ok(stdout)
    } else {
        let msg = stderr.trim();
        if msg.is_empty() {
            Err(format!("adb {:?} failed (exit {status})", args))
        } else {
            Err(msg.to_string())
        }
    }
}

fn adb_exe_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "adb.exe"
    } else {
        "adb"
    }
}

pub fn find_adb() -> Option<PathBuf> {
    let exe_name = adb_exe_name();
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(explicit) = std::env::var("SOUNDY_ADB") {
        if !explicit.trim().is_empty() {
            candidates.push(PathBuf::from(explicit.trim()));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(exe_name));
            candidates.push(dir.join("platform-tools").join(exe_name));
            for ancestor in dir.ancestors().take(4) {
                candidates.push(
                    ancestor
                        .join(".android-sdk")
                        .join("platform-tools")
                        .join(exe_name),
                );
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join(".android-sdk").join("platform-tools").join(exe_name));
        candidates.push(cwd.join("..").join(".android-sdk").join("platform-tools").join(exe_name));
    }
    for env_key in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
        if let Ok(root) = std::env::var(env_key) {
            if !root.trim().is_empty() {
                candidates.push(PathBuf::from(root.trim()).join("platform-tools").join(exe_name));
            }
        }
    }
    if cfg!(target_os = "windows") {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            candidates.push(
                PathBuf::from(local)
                    .join("Android")
                    .join("Sdk")
                    .join("platform-tools")
                    .join(exe_name),
            );
        }
    }
    for path in candidates {
        if path.is_file() {
            return Some(path);
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if cfg!(target_os = "windows") {
        let legacy = PathBuf::from(r"C:\adb").join(exe_name);
        if legacy.is_file() {
            return Some(legacy);
        }
    }
    None
}

pub fn find_apk() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(explicit) = std::env::var("SOUNDY_APK") {
        if !explicit.trim().is_empty() {
            candidates.push(PathBuf::from(explicit.trim()));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("soundy-mixer.apk"));
            for ancestor in dir.ancestors().take(4) {
                candidates.push(ancestor.join("release").join("soundy-mixer.apk"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("release").join("soundy-mixer.apk"));
        candidates.push(cwd.join("..").join("release").join("soundy-mixer.apk"));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        candidates.push(PathBuf::from(appdata).join("Soundy").join("soundy-mixer.apk"));
    }
    candidates.into_iter().find(|path| path.is_file())
}

pub fn parse_devices_output(raw: &str) -> Vec<UsbDevice> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("List of devices") || trimmed.starts_with('*') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(serial) = parts.next() else { continue };
        let Some(state) = parts.next() else { continue };
        let mut model = String::new();
        for token in parts {
            if let Some(val) = token.strip_prefix("model:") {
                model = val.replace('_', " ");
                break;
            }
        }
        out.push(UsbDevice {
            serial: serial.to_string(),
            state: state.to_string(),
            model,
            reversed: false,
        });
    }
    out
}

pub fn has_reverse_port(raw: &str, port: u16) -> bool {
    let needle_4400 = "tcp:4400";
    let needle_port = format!("tcp:{port}");
    raw.lines().any(|line| {
        line.split_whitespace()
            .any(|tok| tok == needle_4400 || tok == needle_port)
    })
}

pub fn scan_usb(server_port: u16) -> UsbSnapshot {
    let apk_path = find_apk();
    let Some(adb) = find_adb() else {
        return UsbSnapshot {
            adb_path: None,
            apk_path,
            devices: Vec::new(),
            error: None,
        };
    };
    let raw = match run_adb(&adb, &["devices", "-l"], Duration::from_secs(6)) {
        Ok(out) => out,
        Err(err) => {
            return UsbSnapshot {
                adb_path: Some(adb),
                apk_path,
                devices: Vec::new(),
                error: Some(err),
            };
        }
    };
    let mut devices = parse_devices_output(&raw);
    for dev in &mut devices {
        if dev.state == "device" {
            if let Ok(rev) = run_adb(&adb, &["-s", &dev.serial, "reverse", "--list"], Duration::from_secs(6)) {
                dev.reversed = has_reverse_port(&rev, server_port);
            }
        }
    }
    UsbSnapshot {
        adb_path: Some(adb),
        apk_path,
        devices,
        error: None,
    }
}

pub fn connect_usb_device(serial: &str, server_port: u16) -> Result<String, String> {
    let adb = find_adb().ok_or_else(|| "ADB tool (adb.exe) was not found".to_string())?;
    let local = format!("tcp:{server_port}");
    run_adb(&adb, &["-s", serial, "reverse", "tcp:4400", &local], Duration::from_secs(6))?;
    if server_port != 4400 {
        let _ = run_adb(&adb, &["-s", serial, "reverse", &local, &local], Duration::from_secs(6));
    }
    Ok(format!(
        "USB tunnel ready on {serial} (phone connects via 127.0.0.1:4400)"
    ))
}

pub fn disconnect_usb_device(serial: &str, server_port: u16) -> Result<String, String> {
    let adb = find_adb().ok_or_else(|| "ADB tool (adb.exe) was not found".to_string())?;
    let _ = run_adb(&adb, &["-s", serial, "reverse", "--remove", "tcp:4400"], Duration::from_secs(6));
    if server_port != 4400 {
        let local = format!("tcp:{server_port}");
        let _ = run_adb(&adb, &["-s", serial, "reverse", "--remove", &local], Duration::from_secs(6));
    }
    Ok(format!("USB tunnel closed on {serial}"))
}

pub fn install_apk_usb(serial: &str) -> Result<String, String> {
    let adb = find_adb().ok_or_else(|| "ADB tool (adb.exe) was not found".to_string())?;
    let apk = find_apk().ok_or_else(|| "soundy-mixer.apk not found next to Soundy".to_string())?;
    let apk_str = apk.to_string_lossy().to_string();
    run_adb(&adb, &["-s", serial, "install", "-r", &apk_str], Duration::from_secs(45))?;
    Ok(format!("Installed soundy-mixer.apk on {serial}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_adb_devices_and_reverse_list() {
        let out = "\
List of devices attached
* daemon not running; starting now at tcp:5037
R5CT12345AB            device product:o1q model:SM_G991B transport_id:1
emulator-5554          unauthorized transport_id:2
";
        let devs = parse_devices_output(out);
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].serial, "R5CT12345AB");
        assert_eq!(devs[0].state, "device");
        assert_eq!(devs[0].model, "SM G991B");
        assert_eq!(devs[1].state, "unauthorized");

        let rev = "UsbFfs tcp:4400 tcp:4400\n";
        assert!(has_reverse_port(rev, 4400));
        assert!(!has_reverse_port("UsbFfs tcp:9000 tcp:9000\n", 4400));
    }
}
