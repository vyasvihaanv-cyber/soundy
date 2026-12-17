//! Pure-Rust JNI hardware integration for `soundy-android`:
//! - `PARTIAL_WAKE_LOCK` keep-alive while operating live
//! - Short one-shot haptic vibration feedback on cue triggers

use std::sync::mpsc::{self, Sender};
use std::sync::OnceLock;

enum DeviceCmd {
    WakeLock(bool),
    Haptic(i64),
}

fn sender() -> &'static Sender<DeviceCmd> {
    static TX: OnceLock<Sender<DeviceCmd>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<DeviceCmd>();
        std::thread::Builder::new()
            .name("soundy-android-device".to_string())
            .spawn(move || worker_loop(rx))
            .ok();
        tx
    })
}

pub fn set_keep_awake(enabled: bool) {
    let _ = sender().send(DeviceCmd::WakeLock(enabled));
}

pub fn trigger_haptic(duration_ms: i64) {
    let _ = sender().send(DeviceCmd::Haptic(duration_ms.clamp(6, 120)));
}

#[cfg(not(target_os = "android"))]
fn worker_loop(rx: mpsc::Receiver<DeviceCmd>) {
    while rx.recv().is_ok() {}
}

#[cfg(target_os = "android")]
fn worker_loop(rx: mpsc::Receiver<DeviceCmd>) {
    use std::mem::ManuallyDrop;

    use jni::objects::{Global, JObject, JValue};
    use jni::{jni_sig, jni_str, JavaVM};

    let mut wake_lock: Option<Global<JObject<'static>>> = None;

    while let Ok(cmd) = rx.recv() {
        let ctx = ndk_context::android_context();
        if ctx.vm().is_null() || ctx.context().is_null() {
            continue;
        }
        let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) };
        let raw_ctx = ctx.context();

        match cmd {
            DeviceCmd::WakeLock(enable) => {
                let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
                    let act =
                        ManuallyDrop::new(unsafe { JObject::from_raw(env, raw_ctx as jni::sys::jobject) });
                    if enable {
                        if wake_lock.is_none() {
                            let svc_key = env.new_string("power")?;
                            let pm = env
                                .call_method(
                                    &*act,
                                    jni_str!("getSystemService"),
                                    jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
                                    &[JValue::Object(&svc_key)],
                                )?
                                .l()?;
                            if !pm.is_null() {
                                let tag = env.new_string("Soundy::LiveWakeLock")?;
                                // PARTIAL_WAKE_LOCK = 1
                                let wl = env
                                    .call_method(
                                        &pm,
                                        jni_str!("newWakeLock"),
                                        jni_sig!("(ILjava/lang/String;)Landroid/os/PowerManager$WakeLock;"),
                                        &[JValue::Int(1), JValue::Object(&tag)],
                                    )?
                                    .l()?;
                                if !wl.is_null() {
                                    env.call_method(
                                        &wl,
                                        jni_str!("setReferenceCounted"),
                                        jni_sig!("(Z)V"),
                                        &[JValue::Bool(false)],
                                    )?;
                                    env.call_method(&wl, jni_str!("acquire"), jni_sig!("()V"), &[])?;
                                    wake_lock = Some(env.new_global_ref(wl)?);
                                }
                            }
                        }
                    } else if let Some(wl) = wake_lock.take() {
                        let held = env
                            .call_method(wl.as_obj(), jni_str!("isHeld"), jni_sig!("()Z"), &[])?
                            .z()?;
                        if held {
                            let _ = env.call_method(wl.as_obj(), jni_str!("release"), jni_sig!("()V"), &[]);
                        }
                    }
                    Ok(())
                });
            }
            DeviceCmd::Haptic(ms) => {
                let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
                    let act =
                        ManuallyDrop::new(unsafe { JObject::from_raw(env, raw_ctx as jni::sys::jobject) });
                    let svc_key = env.new_string("vibrator")?;
                    let vib = env
                        .call_method(
                            &*act,
                            jni_str!("getSystemService"),
                            jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
                            &[JValue::Object(&svc_key)],
                        )?
                        .l()?;
                    if vib.is_null() {
                        return Ok(());
                    }
                    let sdk = env
                        .get_static_field(
                            jni_str!("android/os/Build$VERSION"),
                            jni_str!("SDK_INT"),
                            jni_sig!("I"),
                        )?
                        .i()?;
                    if sdk >= 26 {
                        let effect = env
                            .call_static_method(
                                jni_str!("android/os/VibrationEffect"),
                                jni_str!("createOneShot"),
                                jni_sig!("(JI)Landroid/os/VibrationEffect;"),
                                &[JValue::Long(ms), JValue::Int(-1)],
                            )?
                            .l()?;
                        if !effect.is_null() {
                            let _ = env.call_method(
                                &vib,
                                jni_str!("vibrate"),
                                jni_sig!("(Landroid/os/VibrationEffect;)V"),
                                &[JValue::Object(&effect)],
                            );
                        }
                    } else {
                        let _ = env.call_method(
                            &vib,
                            jni_str!("vibrate"),
                            jni_sig!("(J)V"),
                            &[JValue::Long(ms)],
                        );
                    }
                    Ok(())
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_helpers_no_panic_on_host() {
        set_keep_awake(true);
        set_keep_awake(false);
        trigger_haptic(18);
    }
}
