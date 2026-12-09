//! The calls `dev.olink.pad.Native` makes.

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;

fn get(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(Into::into).unwrap_or_default()
}

fn out(env: &mut JNIEnv, s: Option<String>) -> jstring {
    match s.and_then(|s| env.new_string(s).ok()) {
        Some(j) => j.into_raw(),
        None => std::ptr::null_mut(),
    }
}

/// Start the phone server (once per process).
#[no_mangle]
pub extern "system" fn Java_dev_olink_pad_Native_start(mut env: JNIEnv, _: JClass, data_dir: JString, name: JString, pc_id: JString) {
    let cfg = crate::Config { data_dir: get(&mut env, &data_dir).into(), name: get(&mut env, &name), pc_id: get(&mut env, &pc_id) };
    if crate::CONFIG.set(cfg).is_err() {
        return; // already running
    }
    crate::logcat::redirect_stdio();
    std::thread::Builder::new()
        .name("olink-core".into())
        .spawn(|| {
            let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
                Ok(rt) => rt,
                Err(e) => return crate::log(&format!("runtime: {e}")),
            };
            loop {
                match rt.block_on(crate::conn::run()) {
                    Ok(()) => break,
                    Err(e) => {
                        crate::log(&format!("server stopped: {e:#}; restarting in 5 s"));
                        crate::emit(serde_json::json!({ "t": "error", "msg": format!("{e:#}") }));
                        std::thread::sleep(std::time::Duration::from_secs(5));
                    }
                }
            }
        })
        .ok();
}

/// The next event as JSON, or null after `timeout_ms`.
#[no_mangle]
pub extern "system" fn Java_dev_olink_pad_Native_nextEvent(mut env: JNIEnv, _: JClass, timeout_ms: jlong) -> jstring {
    let ev = crate::next_event(timeout_ms.max(0) as u64);
    out(&mut env, ev)
}

/// The latest QR event (JSON), or null before the network is up.
#[no_mangle]
pub extern "system" fn Java_dev_olink_pad_Native_currentQr(mut env: JNIEnv, _: JClass) -> jstring {
    let qr = crate::conn::LAST_QR.lock().unwrap_or_else(|p| p.into_inner()).clone();
    out(&mut env, qr)
}

#[no_mangle]
pub extern "system" fn Java_dev_olink_pad_Native_status(mut env: JNIEnv, _: JClass) -> jstring {
    let s = crate::conn::status_json();
    out(&mut env, Some(s))
}

/// Tablet clipboard → phone. False when no phone is connected.
#[no_mangle]
pub extern "system" fn Java_dev_olink_pad_Native_sendClip(mut env: JNIEnv, _: JClass, text: JString) -> jboolean {
    let t = get(&mut env, &text);
    if !t.is_empty() && crate::conn::send_clip(t) { JNI_TRUE } else { JNI_FALSE }
}

#[no_mangle]
pub extern "system" fn Java_dev_olink_pad_Native_answerPair(_: JNIEnv, _: JClass, id: jint, allow: jboolean) {
    crate::conn::answer_pair(id as u32, allow != JNI_FALSE);
}
