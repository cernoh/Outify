#[macro_use]
extern crate log;

pub mod jni_impl;
pub mod jni_utils;
pub mod metadata;

pub mod oauth;
pub mod offline;
pub mod session;
pub mod spclient;
pub mod types;
pub mod spotify;
pub mod outifyuri;

mod playback;
mod profile;
mod spirc;

use std::path::PathBuf;

// Exposing required librespot structs
pub use librespot_core::authentication::Credentials;
pub use librespot_playback::audio_backend::android::{AndroidSink, PcmCallback};
pub use librespot_playback::config::AudioFormat;

use once_cell::sync::OnceCell;

use jni::JNIEnv;
use jni::JavaVM;
use jni::objects::{JClass, JObject, JString};
use jni::sys::{jboolean, jint, jlong, jstring};

use tokio::runtime::Runtime;

static TOKIO_RUNTIME: OnceCell<Runtime> = OnceCell::new();
static JVM: OnceCell<JavaVM> = OnceCell::new();

static FILES_DIR: OnceCell<PathBuf> = OnceCell::new();

#[unsafe(no_mangle)]
pub extern "system" fn JNI_OnLoad(vm: JavaVM, _reserved: *mut std::os::raw::c_void) -> jint {
    let _ = JVM.set(vm);
    jni::sys::JNI_VERSION_1_6
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cc_tomko_outify_LibrespotFfi_libInit(
    mut env: JNIEnv,
    _class: JClass,
    context: JObject,
    client_id: JString,
    client_secret: JString,
) {
    let jvm = env.get_java_vm().unwrap();

    // Setup TOKIO
    TOKIO_RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to create Tokio runtime!")
    });

    // Initialize logger
    crate::jni_utils::logger::AndroidLogger::init(jvm, log::LevelFilter::Debug).unwrap();
    unsafe {
        std::env::set_var("RUST_BACKTRACE", "1");
    }
    std::panic::set_hook(Box::new(|info| {
        log::error!("panic: {info}");
    }));

    let files_dir = crate::jni_utils::folders::get_android_dir(&mut env, &context, "getFilesDir");

    if FILES_DIR.set(files_dir).is_err() {
        error!("files dir already set");
    }

    session::init_session_container();
    spirc::init_spirc_container();

    // Getting Spotify credentials
    let client_id: String = match env.get_string(&client_id) {
        Ok(i) => i.into(),
        Err(e) => {
            error!("failed to read client_id from jni: {e}");
            return;
        },
    };

    let client_secret: String = match env.get_string(&client_secret) {
        Ok(i) => i.into(),
        Err(e) => {
            error!("failed to read client_secret from jni: {e}");
            return;
        },
    };

    spotify::client::init_client(client_id, client_secret);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cc_tomko_outify_LibrespotFfi_updateClientCredentials(
    mut env: JNIEnv,
    _class: JClass,
    client_id: JString,
    client_secret: JString,
) {
    let client_id: String = match env.get_string(&client_id) {
        Ok(i) => i.into(),
        Err(e) => {
            error!("failed to read client_id from jni: {e}");
            return;
        }
    };

    let client_secret: String = match env.get_string(&client_secret) {
        Ok(i) => i.into(),
        Err(e) => {
            error!("failed to read client_secret from jni: {e}");
            return;
        }
    };

    spotify::client::update_client(client_id, client_secret);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cc_tomko_outify_LibrespotFfi_setAudioCacheSizeLimit(
    _env: JNIEnv,
    _class: JClass,
    bytes: jlong,
) {
    crate::offline::set_audio_cache_size_limit(bytes.max(0) as u64);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cc_tomko_outify_LibrespotFfi_setOfflineCachePolicy(
    _env: JNIEnv,
    _class: JClass,
    enabled: jboolean,
) {
    crate::offline::set_offline_cache_policy(enabled == jni::sys::JNI_TRUE);
}

/// Whether the offline-cache policy is currently preventing network
/// fallback. Only true when it was enabled AND all required key/material
/// paths (credentials file + audio cache directory) are already available.
#[unsafe(no_mangle)]
pub extern "system" fn Java_cc_tomko_outify_LibrespotFfi_isOfflineCachePolicyActive(
    _env: JNIEnv,
    _class: JClass,
) -> jboolean {
    let active = crate::FILES_DIR
        .get()
        .map_or(false, |dir| crate::offline::policy_active(dir));
    if active { jni::sys::JNI_TRUE } else { jni::sys::JNI_FALSE }
}

/// Whether the given track URI is available in the offline audio cache.
/// Only verifiable for playable single-item URIs of tracks seen this
/// session; anything else reports false (callers must not treat that as a
/// guarantee).
#[unsafe(no_mangle)]
pub extern "system" fn Java_cc_tomko_outify_LibrespotFfi_isTrackCached(
    mut env: JNIEnv,
    _class: JClass,
    juri: JString,
) -> jboolean {
    let cached = match env.get_string(&juri) {
        Ok(uri) => crate::FILES_DIR.get().map_or(false, |dir| {
            crate::offline::is_track_cached(dir, &uri.to_string_lossy()).unwrap_or(false)
        }),
        Err(e) => {
            error!("failed to read track uri for isTrackCached: {e}");
            false
        }
    };
    if cached { jni::sys::JNI_TRUE } else { jni::sys::JNI_FALSE }
}

/// JSON status of the offline cache (policy state, materials availability,
/// cache usage, size limit) for the settings UI.
#[unsafe(no_mangle)]
pub extern "system" fn Java_cc_tomko_outify_LibrespotFfi_getOfflineCacheStatus(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    let files_dir = crate::FILES_DIR.get().map(|dir| dir.as_path());
    let status = crate::offline::offline_status(files_dir, crate::offline::audio_cache_size_limit());
    match env.new_string(status) {
        Ok(jni_str) => jni_str.into_raw(),
        Err(e) => {
            error!("failed to build offline cache status string: {e}");
            std::ptr::null_mut()
        }
    }
}
