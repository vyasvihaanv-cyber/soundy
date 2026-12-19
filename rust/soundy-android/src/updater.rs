use soundy_core::UpdateCheck;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallOutcome {
    PromptLaunched,
    PermissionSettingsOpened,
}

/// Formats a human-readable download progress label for the Android UI.
pub fn format_progress_label(done: u64, total: u64) -> String {
    if total > 0 {
        let pct = ((done.saturating_mul(100)) / total).min(100);
        let done_mb = done as f64 / (1024.0 * 1024.0);
        let total_mb = total as f64 / (1024.0 * 1024.0);
        format!("{pct}% ({done_mb:.1} / {total_mb:.1} MB)")
    } else if done > 0 {
        let done_mb = done as f64 / (1024.0 * 1024.0);
        format!("Downloading ({done_mb:.1} MB)...")
    } else {
        "Starting download...".to_string()
    }
}

/// Resolves an APK path advertised by `soundyd` (`/soundy-mixer.apk`) against the connected server base URL.
pub fn desktop_apk_url(base_url: &str, apk_path: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let path = if apk_path.starts_with('/') {
        apk_path.to_string()
    } else {
        format!("/{apk_path}")
    };
    format!("{base}{path}")
}

/// Fetches the latest Soundy GitHub release metadata using Android's OS TLS stack via JNI.
pub fn check_latest_release() -> Result<UpdateCheck, String> {
    #[cfg(target_os = "android")]
    {
        let body = android_jni::http_get_text(soundy_core::GITHUB_LATEST_API)?;
        soundy_core::parse_github_release(env!("CARGO_PKG_VERSION"), &body)
            .map_err(|err| format!("Invalid release metadata: {err}"))
    }
    #[cfg(not(target_os = "android"))]
    {
        Err("In-app Android updates run on Android devices only.".to_string())
    }
}

/// Downloads `apk_url` with Android `DownloadManager` and launches the OS package installer prompt.
pub fn download_and_install_apk<F>(apk_url: &str, on_progress: F) -> Result<InstallOutcome, String>
where
    F: FnMut(u64, u64),
{
    #[cfg(target_os = "android")]
    {
        android_jni::download_and_install_apk(apk_url, on_progress)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (apk_url, on_progress);
        Err("APK installation runs on Android devices only.".to_string())
    }
}

/// Opens a web link in Android's default browser.
pub fn open_url(url: &str) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        android_jni::open_url(url)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = url;
        Ok(())
    }
}

#[cfg(target_os = "android")]
mod android_jni {
    use std::mem::ManuallyDrop;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use jni::objects::{JObject, JString, JValue};
    use jni::{jni_sig, jni_str, Env, JavaVM};

    use super::InstallOutcome;

    struct JniMsg(String);

    impl From<jni::errors::Error> for JniMsg {
        fn from(err: jni::errors::Error) -> Self {
            Self(format!("Android system call failed: {err}"))
        }
    }

    fn java_vm_and_ctx() -> Result<(JavaVM, *mut std::ffi::c_void), String> {
        let ctx = ndk_context::android_context();
        if ctx.vm().is_null() || ctx.context().is_null() {
            return Err("Android context not ready yet.".to_string());
        }
        let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) };
        Ok((vm, ctx.context()))
    }

    unsafe fn borrow_activity<'local>(
        env: &Env<'local>,
        raw: *mut std::ffi::c_void,
    ) -> ManuallyDrop<JObject<'local>> {
        ManuallyDrop::new(JObject::from_raw(env, raw as jni::sys::jobject))
    }

    pub fn open_url(url: &str) -> Result<(), String> {
        let (vm, raw_ctx) = java_vm_and_ctx()?;
        vm.attach_current_thread(|env| -> Result<(), JniMsg> {
            let act = unsafe { borrow_activity(env, raw_ctx) };
            let url_str = env.new_string(url)?;
            let uri = env
                .call_static_method(
                    jni_str!("android/net/Uri"),
                    jni_str!("parse"),
                    jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
                    &[JValue::Object(&url_str)],
                )?
                .l()?;
            let action = env.new_string("android.intent.action.VIEW")?;
            let intent = env.new_object(
                jni_str!("android/content/Intent"),
                jni_sig!("(Ljava/lang/String;Landroid/net/Uri;)V"),
                &[JValue::Object(&action), JValue::Object(&uri)],
            )?;
            // FLAG_ACTIVITY_NEW_TASK (0x10000000)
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

    pub fn http_get_text(url: &str) -> Result<String, String> {
        let (vm, _raw_ctx) = java_vm_and_ctx()?;
        vm.attach_current_thread(|env| -> Result<String, JniMsg> {
            let url_str = env.new_string(url)?;
            let url_obj = env.new_object(
                jni_str!("java/net/URL"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&url_str)],
            )?;
            let conn = env
                .call_method(
                    &url_obj,
                    jni_str!("openConnection"),
                    jni_sig!("()Ljava/net/URLConnection;"),
                    &[],
                )?
                .l()?;

            let get_str = env.new_string("GET")?;
            env.call_method(
                &conn,
                jni_str!("setRequestMethod"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&get_str)],
            )?;
            env.call_method(
                &conn,
                jni_str!("setConnectTimeout"),
                jni_sig!("(I)V"),
                &[JValue::Int(10_000)],
            )?;
            env.call_method(
                &conn,
                jni_str!("setReadTimeout"),
                jni_sig!("(I)V"),
                &[JValue::Int(12_000)],
            )?;

            let accept_k = env.new_string("Accept")?;
            let accept_v = env.new_string("application/vnd.github+json")?;
            env.call_method(
                &conn,
                jni_str!("setRequestProperty"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
                &[JValue::Object(&accept_k), JValue::Object(&accept_v)],
            )?;
            let ua_k = env.new_string("User-Agent")?;
            let ua_v = env.new_string(concat!("Soundy-Android/", env!("CARGO_PKG_VERSION")))?;
            env.call_method(
                &conn,
                jni_str!("setRequestProperty"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
                &[JValue::Object(&ua_k), JValue::Object(&ua_v)],
            )?;

            let code = env
                .call_method(&conn, jni_str!("getResponseCode"), jni_sig!("()I"), &[])?
                .i()?;
            if !(200..300).contains(&code) {
                let _ = env.call_method(&conn, jni_str!("disconnect"), jni_sig!("()V"), &[]);
                return Err(JniMsg(format!("GitHub returned HTTP {code}")));
            }

            let stream = match env.call_method(
                &conn,
                jni_str!("getInputStream"),
                jni_sig!("()Ljava/io/InputStream;"),
                &[],
            ) {
                Ok(v) => match v.l() {
                    Ok(obj) => obj,
                    Err(err) => {
                        let _ = env.call_method(&conn, jni_str!("disconnect"), jni_sig!("()V"), &[]);
                        return Err(err.into());
                    }
                },
                Err(err) => {
                    let _ = env.call_method(&conn, jni_str!("disconnect"), jni_sig!("()V"), &[]);
                    return Err(err.into());
                }
            };

            let read_res = (|| -> Result<Vec<u8>, JniMsg> {
                let mut bytes = Vec::with_capacity(16 * 1024);
                let jarr = env.new_byte_array(4096)?;
                let mut buf = [0i8; 4096];
                loop {
                    let read = env
                        .call_method(
                            &stream,
                            jni_str!("read"),
                            jni_sig!("([B)I"),
                            &[JValue::Object(&jarr)],
                        )?
                        .i()?;
                    if read <= 0 {
                        break;
                    }
                    let count = read as usize;
                    jarr.get_region(env, 0, &mut buf[..count])?;
                    bytes.extend(buf[..count].iter().map(|b| *b as u8));
                    if bytes.len() > 2 * 1024 * 1024 {
                        break;
                    }
                }
                Ok(bytes)
            })();

            let _ = env.call_method(&stream, jni_str!("close"), jni_sig!("()V"), &[]);
            let _ = env.call_method(&conn, jni_str!("disconnect"), jni_sig!("()V"), &[]);
            let bytes = read_res?;

            String::from_utf8(bytes)
                .map_err(|_| JniMsg("Invalid UTF-8 in GitHub release response".to_string()))
        })
        .map_err(|e| e.0)
    }

    fn check_and_maybe_open_install_permission(
        env: &mut Env<'_>,
        act: &JObject<'_>,
    ) -> Result<bool, JniMsg> {
        let sdk = env
            .get_static_field(
                jni_str!("android/os/Build$VERSION"),
                jni_str!("SDK_INT"),
                jni_sig!("I"),
            )?
            .i()?;
        if sdk < 26 {
            return Ok(true);
        }

        let pm = env
            .call_method(
                act,
                jni_str!("getPackageManager"),
                jni_sig!("()Landroid/content/pm/PackageManager;"),
                &[],
            )?
            .l()?;
        let allowed = env
            .call_method(&pm, jni_str!("canRequestPackageInstalls"), jni_sig!("()Z"), &[])?
            .z()?;
        if allowed {
            return Ok(true);
        }

        let pkg_obj = env
            .call_method(act, jni_str!("getPackageName"), jni_sig!("()Ljava/lang/String;"), &[])?
            .l()?;
        let pkg_cast = env.as_cast::<JString>(&pkg_obj)?;
        let pkg_name = pkg_cast.mutf8_chars(env)?.to_str().into_owned();
        let pkg_uri_str = env.new_string(format!("package:{pkg_name}"))?;
        let pkg_uri = env
            .call_static_method(
                jni_str!("android/net/Uri"),
                jni_str!("parse"),
                jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
                &[JValue::Object(&pkg_uri_str)],
            )?
            .l()?;
        let action = env.new_string("android.settings.MANAGE_UNKNOWN_APP_SOURCES")?;
        let intent = env.new_object(
            jni_str!("android/content/Intent"),
            jni_sig!("(Ljava/lang/String;Landroid/net/Uri;)V"),
            &[JValue::Object(&action), JValue::Object(&pkg_uri)],
        )?;
        env.call_method(
            &intent,
            jni_str!("addFlags"),
            jni_sig!("(I)Landroid/content/Intent;"),
            &[JValue::Int(0x1000_0000)],
        )?;
        env.call_method(
            act,
            jni_str!("startActivity"),
            jni_sig!("(Landroid/content/Intent;)V"),
            &[JValue::Object(&intent)],
        )?;
        Ok(false)
    }

    pub fn download_and_install_apk<F>(
        apk_url: &str,
        mut on_progress: F,
    ) -> Result<InstallOutcome, String>
    where
        F: FnMut(u64, u64),
    {
        let (vm, raw_ctx) = java_vm_and_ctx()?;

        // Step 1: ensure user allowed unknown app installs on Android 8+ (API 26+).
        let can_install = vm
            .attach_current_thread(|env| -> Result<bool, JniMsg> {
                let act = unsafe { borrow_activity(env, raw_ctx) };
                check_and_maybe_open_install_permission(env, &act)
            })
            .map_err(|e| e.0)?;

        if !can_install {
            return Ok(InstallOutcome::PermissionSettingsOpened);
        }

        // Step 2: enqueue download in Android's DownloadManager.
        let download_id = vm
            .attach_current_thread(|env| -> Result<i64, JniMsg> {
                let act = unsafe { borrow_activity(env, raw_ctx) };
                let svc_key = env.new_string("download")?;
                let dm = env
                    .call_method(
                        &*act,
                        jni_str!("getSystemService"),
                        jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
                        &[JValue::Object(&svc_key)],
                    )?
                    .l()?;
                if dm.is_null() {
                    return Err(JniMsg("DownloadManager service unavailable".to_string()));
                }

                let url_str = env.new_string(apk_url)?;
                let uri = env
                    .call_static_method(
                        jni_str!("android/net/Uri"),
                        jni_str!("parse"),
                        jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
                        &[JValue::Object(&url_str)],
                    )?
                    .l()?;

                let req = env.new_object(
                    jni_str!("android/app/DownloadManager$Request"),
                    jni_sig!("(Landroid/net/Uri;)V"),
                    &[JValue::Object(&uri)],
                )?;

                let title = env.new_string("Soundy Mixer Update")?;
                env.call_method(
                    &req,
                    jni_str!("setTitle"),
                    jni_sig!("(Ljava/lang/CharSequence;)Landroid/app/DownloadManager$Request;"),
                    &[JValue::Object(&title)],
                )?;
                let desc = env.new_string("Downloading updated APK...")?;
                env.call_method(
                    &req,
                    jni_str!("setDescription"),
                    jni_sig!("(Ljava/lang/CharSequence;)Landroid/app/DownloadManager$Request;"),
                    &[JValue::Object(&desc)],
                )?;
                let mime = env.new_string("application/vnd.android.package-archive")?;
                env.call_method(
                    &req,
                    jni_str!("setMimeType"),
                    jni_sig!("(Ljava/lang/String;)Landroid/app/DownloadManager$Request;"),
                    &[JValue::Object(&mime)],
                )?;
                // VISIBILITY_VISIBLE_NOTIFY_COMPLETED = 1
                env.call_method(
                    &req,
                    jni_str!("setNotificationVisibility"),
                    jni_sig!("(I)Landroid/app/DownloadManager$Request;"),
                    &[JValue::Int(1)],
                )?;

                let ts = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let dir_type = env.new_string("Download")?;
                let sub_path = env.new_string(format!("soundy-mixer-{ts}.apk"))?;
                env.call_method(
                    &req,
                    jni_str!("setDestinationInExternalFilesDir"),
                    jni_sig!(
                        "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)Landroid/app/DownloadManager$Request;"
                    ),
                    &[
                        JValue::Object(&*act),
                        JValue::Object(&dir_type),
                        JValue::Object(&sub_path),
                    ],
                )?;

                let id = env
                    .call_method(
                        &dm,
                        jni_str!("enqueue"),
                        jni_sig!("(Landroid/app/DownloadManager$Request;)J"),
                        &[JValue::Object(&req)],
                    )?
                    .j()?;
                Ok(id)
            })
            .map_err(|e| e.0)?;

        // Step 3: poll DownloadManager until finished, then prompt package installer.
        let started = Instant::now();
        let timeout = Duration::from_secs(180);
        loop {
            if started.elapsed() > timeout {
                return Err("Update download timed out.".to_string());
            }

            #[derive(PartialEq, Eq)]
            enum PollState {
                Running,
                Success,
                Failed(i32),
            }

            let (state, done, total) = vm
                .attach_current_thread(|env| -> Result<(PollState, u64, u64), JniMsg> {
                    let act = unsafe { borrow_activity(env, raw_ctx) };
                    let svc_key = env.new_string("download")?;
                    let dm = env
                        .call_method(
                            &*act,
                            jni_str!("getSystemService"),
                            jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
                            &[JValue::Object(&svc_key)],
                        )?
                        .l()?;

                    let query = env.new_object(
                        jni_str!("android/app/DownloadManager$Query"),
                        jni_sig!("()V"),
                        &[],
                    )?;
                    let ids = env.new_long_array(1)?;
                    ids.set_region(env, 0, &[download_id])?;
                    env.call_method(
                        &query,
                        jni_str!("setFilterById"),
                        jni_sig!("([J)Landroid/app/DownloadManager$Query;"),
                        &[JValue::Object(&ids)],
                    )?;

                    let cursor = env
                        .call_method(
                            &dm,
                            jni_str!("query"),
                            jni_sig!("(Landroid/app/DownloadManager$Query;)Landroid/database/Cursor;"),
                            &[JValue::Object(&query)],
                        )?
                        .l()?;
                    if cursor.is_null() {
                        return Err(JniMsg("Download disappeared.".to_string()));
                    }

                    let poll_res = (|| -> Result<(PollState, u64, u64), JniMsg> {
                        let has_row = env
                            .call_method(&cursor, jni_str!("moveToFirst"), jni_sig!("()Z"), &[])?
                            .z()?;
                        if !has_row {
                            return Err(JniMsg("Download was cancelled.".to_string()));
                        }

                        let status_col_name = env.new_string("status")?;
                        let status_col = env
                            .call_method(
                                &cursor,
                                jni_str!("getColumnIndex"),
                                jni_sig!("(Ljava/lang/String;)I"),
                                &[JValue::Object(&status_col_name)],
                            )?
                            .i()?;
                        let done_col_name = env.new_string("bytes_so_far")?;
                        let done_col = env
                            .call_method(
                                &cursor,
                                jni_str!("getColumnIndex"),
                                jni_sig!("(Ljava/lang/String;)I"),
                                &[JValue::Object(&done_col_name)],
                            )?
                            .i()?;
                        let total_col_name = env.new_string("total_size")?;
                        let total_col = env
                            .call_method(
                                &cursor,
                                jni_str!("getColumnIndex"),
                                jni_sig!("(Ljava/lang/String;)I"),
                                &[JValue::Object(&total_col_name)],
                            )?
                            .i()?;
                        let reason_col_name = env.new_string("reason")?;
                        let reason_col = env
                            .call_method(
                                &cursor,
                                jni_str!("getColumnIndex"),
                                jni_sig!("(Ljava/lang/String;)I"),
                                &[JValue::Object(&reason_col_name)],
                            )?
                            .i()?;

                        let status = if status_col >= 0 {
                            env.call_method(&cursor, jni_str!("getInt"), jni_sig!("(I)I"), &[JValue::Int(status_col)])?
                                .i()?
                        } else {
                            0
                        };
                        let done = if done_col >= 0 {
                            env.call_method(&cursor, jni_str!("getLong"), jni_sig!("(I)J"), &[JValue::Int(done_col)])?
                                .j()?
                                .max(0) as u64
                        } else {
                            0
                        };
                        let total = if total_col >= 0 {
                            env.call_method(&cursor, jni_str!("getLong"), jni_sig!("(I)J"), &[JValue::Int(total_col)])?
                                .j()?
                                .max(0) as u64
                        } else {
                            0
                        };
                        let reason = if reason_col >= 0 {
                            env.call_method(&cursor, jni_str!("getInt"), jni_sig!("(I)I"), &[JValue::Int(reason_col)])?
                                .i()?
                        } else {
                            0
                        };

                        // DownloadManager constants: STATUS_SUCCESSFUL = 8, STATUS_FAILED = 16
                        let poll = match status {
                            8 => PollState::Success,
                            16 => PollState::Failed(reason),
                            _ => PollState::Running,
                        };
                        Ok((poll, done, total))
                    })();

                    let _ = env.call_method(&cursor, jni_str!("close"), jni_sig!("()V"), &[]);
                    poll_res
                })
                .map_err(|e| e.0)?;

            on_progress(done, total);

            match state {
                PollState::Running => std::thread::sleep(Duration::from_millis(250)),
                PollState::Failed(code) => {
                    return Err(format!("Android download failed (reason {code})."));
                }
                PollState::Success => break,
            }
        }

        // Step 4: launch Android's package installer via content:// URI returned by DownloadManager.
        vm.attach_current_thread(|env| -> Result<(), JniMsg> {
            let act = unsafe { borrow_activity(env, raw_ctx) };
            let svc_key = env.new_string("download")?;
            let dm = env
                .call_method(
                    &*act,
                    jni_str!("getSystemService"),
                    jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
                    &[JValue::Object(&svc_key)],
                )?
                .l()?;
            let content_uri = env
                .call_method(
                    &dm,
                    jni_str!("getUriForDownloadedFile"),
                    jni_sig!("(J)Landroid/net/Uri;"),
                    &[JValue::Long(download_id)],
                )?
                .l()?;
            if content_uri.is_null() {
                return Err(JniMsg("Downloaded APK URI was unavailable.".to_string()));
            }

            let action = env.new_string("android.intent.action.VIEW")?;
            let intent = env.new_object(
                jni_str!("android/content/Intent"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&action)],
            )?;
            let mime = env.new_string("application/vnd.android.package-archive")?;
            env.call_method(
                &intent,
                jni_str!("setDataAndType"),
                jni_sig!("(Landroid/net/Uri;Ljava/lang/String;)Landroid/content/Intent;"),
                &[JValue::Object(&content_uri), JValue::Object(&mime)],
            )?;
            // FLAG_ACTIVITY_NEW_TASK (0x10000000) | FLAG_GRANT_READ_URI_PERMISSION (0x00000001)
            env.call_method(
                &intent,
                jni_str!("addFlags"),
                jni_sig!("(I)Landroid/content/Intent;"),
                &[JValue::Int(0x1000_0001)],
            )?;
            env.call_method(
                &*act,
                jni_str!("startActivity"),
                jni_sig!("(Landroid/content/Intent;)V"),
                &[JValue::Object(&intent)],
            )?;
            Ok(())
        })
        .map_err(|e| e.0)?;

        Ok(InstallOutcome::PromptLaunched)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_progress_cleanly() {
        assert_eq!(format_progress_label(0, 0), "Starting download...");
        assert_eq!(format_progress_label(3 * 1024 * 1024, 6 * 1024 * 1024), "50% (3.0 / 6.0 MB)");
        assert_eq!(format_progress_label(2 * 1024 * 1024, 0), "Downloading (2.0 MB)...");
    }

    #[test]
    fn builds_desktop_apk_url() {
        assert_eq!(
            desktop_apk_url("http://192.168.1.10:4400/", "/soundy-mixer.apk"),
            "http://192.168.1.10:4400/soundy-mixer.apk"
        );
        assert_eq!(
            desktop_apk_url("http://127.0.0.1:4400", "soundy-mixer.apk"),
            "http://127.0.0.1:4400/soundy-mixer.apk"
        );
    }
}
