//! Offline-cache policy and status for Outify.
//!
//! What is supported:
//! - Audio cache lives in durable app storage (`filesDir/audio-cache`) with a
//!   bounded size, separate from the credentials file (`filesDir/credentials.json`).
//! - A native policy flag that, when enabled AND all required materials
//!   (credentials file + audio cache directory) are present, prevents the
//!   network fallback: tracks that were previously played (so their file id is
//!   known) and whose encrypted audio is no longer cached are refused instead
//!   of being re-downloaded.
//!
//! What is NOT supported (and must not be claimed):
//! - Full offline playback: librespot still needs a network session for audio
//!   keys and metadata; audio keys are not persisted.
//! - Jam: not implemented, no Jam endpoints are wired.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        LazyLock, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use librespot_core::SpotifyUri;

/// Default bound for the durable audio cache (512 MiB). `0` means unlimited.
pub const DEFAULT_AUDIO_CACHE_SIZE_LIMIT_BYTES: u64 = 512 * 1024 * 1024;

/// Durable audio cache size limit in bytes, `0` = unlimited. Applied when the
/// session (and its cache) is (re)created.
static AUDIO_CACHE_SIZE_LIMIT: AtomicU64 = AtomicU64::new(DEFAULT_AUDIO_CACHE_SIZE_LIMIT_BYTES);

/// Native offline-cache policy flag. Only effective while
/// [`policy_active`] returns true (flag set AND all required materials
/// available).
static OFFLINE_CACHE_POLICY: AtomicBool = AtomicBool::new(false);

/// In-memory `track id (base62) -> audio file id (base16)` mapping, fed from
/// `PlayerEvent::TrackChanged` so the native layer can verify whether a
/// previously played track is still in the offline audio cache. Not persisted:
/// it only covers tracks seen during this session, which is exactly the set
/// that can be checked without a network request.
static TRACK_FILE_REGISTRY: LazyLock<RwLock<HashMap<String, String>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

/// Directory holding the durable, size-bounded audio cache.
pub fn audio_cache_dir(files_dir: &Path) -> PathBuf {
    files_dir.join("audio-cache")
}

/// Path of the persisted credentials file (kept outside the audio cache so the
/// size limiter never prunes it).
pub fn credentials_file(files_dir: &Path) -> PathBuf {
    files_dir.join("credentials.json")
}

pub fn set_audio_cache_size_limit(bytes: u64) {
    AUDIO_CACHE_SIZE_LIMIT.store(bytes, Ordering::Release);
}

pub fn audio_cache_size_limit() -> u64 {
    AUDIO_CACHE_SIZE_LIMIT.load(Ordering::Acquire)
}

pub fn set_offline_cache_policy(enabled: bool) {
    OFFLINE_CACHE_POLICY.store(enabled, Ordering::Release);
}

pub fn offline_cache_policy() -> bool {
    OFFLINE_CACHE_POLICY.load(Ordering::Acquire)
}

/// Whether all required key/material paths for offline-cache playback are
/// already available: the persisted credentials file and the audio cache
/// directory.
pub fn offline_materials_ready(files_dir: &Path) -> bool {
    credentials_file(files_dir).is_file() && audio_cache_dir(files_dir).is_dir()
}

/// The policy prevents network fallback only when it was enabled AND all
/// required materials are available.
pub fn policy_active(files_dir: &Path) -> bool {
    offline_cache_policy() && offline_materials_ready(files_dir)
}

/// Whether the encrypted audio file for the given file id (base16 hex, 40
/// chars) is present in the durable audio cache.
pub fn is_file_cached(files_dir: &Path, file_id_hex: &str) -> bool {
    if file_id_hex.len() != 40 || !file_id_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let dir = audio_cache_dir(files_dir);
    dir.join(&file_id_hex[0..2]).join(&file_id_hex[2..]).is_file()
}

/// Records the audio file id used for a track that just started playing.
pub fn record_track_file(track_id: &str, file_id_hex: &str) {
    if let Ok(mut guard) = TRACK_FILE_REGISTRY.write() {
        guard.insert(track_id.to_owned(), file_id_hex.to_owned());
    }
}

/// Whether the track identified by `uri` is available in the offline audio
/// cache. Returns `None` when the track cannot be resolved offline (not seen
/// this session, or not a playable single-item URI) — callers must treat that
/// as "cannot verify" and keep the normal network behavior.
pub fn is_track_cached(files_dir: &Path, uri: &str) -> Option<bool> {
    let track_id = match SpotifyUri::from_uri(uri) {
        Ok(SpotifyUri::Track { id }) | Ok(SpotifyUri::Episode { id }) => id.to_base62(),
        _ => return None,
    };
    let file_id_hex = TRACK_FILE_REGISTRY.read().ok()?.get(&track_id)?.clone();
    Some(is_file_cached(files_dir, &file_id_hex))
}

/// Number of cached audio files and their total size in bytes.
pub fn cache_stats(files_dir: &Path) -> (usize, u64) {
    let audio_dir = audio_cache_dir(files_dir);
    let mut files = 0usize;
    let mut bytes = 0u64;

    if let Ok(entries) = std::fs::read_dir(&audio_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Ok(sub) = std::fs::read_dir(&path) {
                    for file in sub.flatten() {
                        if let Ok(meta) = file.metadata() {
                            if meta.is_file() {
                                files += 1;
                                bytes += meta.len();
                            }
                        }
                    }
                }
            } else if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    files += 1;
                    bytes += meta.len();
                }
            }
        }
    }

    (files, bytes)
}

/// JSON status string for the settings UI. Honest about what is supported:
/// policy state, materials availability, cache size and usage. It does not
/// claim offline playback.
pub fn offline_status(files_dir: Option<&Path>, size_limit_bytes: u64) -> String {
    let (materials_ready, active, cached_files, cached_bytes, credentials) = match files_dir {
        Some(dir) => {
            let (files, bytes) = cache_stats(dir);
            (
                offline_materials_ready(dir),
                policy_active(dir),
                files,
                bytes,
                credentials_file(dir).is_file(),
            )
        }
        None => (false, false, 0, 0, false),
    };

    serde_json::json!({
        "policyEnabled": offline_cache_policy(),
        "materialsReady": materials_ready,
        "policyActive": active,
        "audioCacheSizeLimitBytes": size_limit_bytes,
        "cachedFiles": cached_files,
        "cachedBytes": cached_bytes,
        "credentialsPresent": credentials,
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use librespot_core::cache::Cache;
    use librespot_core::FileId;
    use std::io::Cursor;
    use std::time::Duration;

    /// Serializes tests that mutate the global policy flag / size limit.
    static POLICY_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "outify-offline-test-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cache_layout_keeps_credentials_outside_audio_dir() {
        let files = temp_dir("layout");
        let audio = audio_cache_dir(&files);
        let credentials = credentials_file(&files);

        assert_eq!(audio, files.join("audio-cache"));
        assert_eq!(credentials, files.join("credentials.json"));
        assert!(credentials.starts_with(&files));
        assert!(!credentials.starts_with(&audio), "credentials must not be prunable by the audio size limiter");
        assert!(audio.starts_with(&files));

        cleanup(&files);
    }

    #[test]
    fn materials_ready_requires_credentials_and_audio_dir() {
        let files = temp_dir("materials");

        assert!(!offline_materials_ready(&files), "empty dir is not ready");

        std::fs::create_dir_all(audio_cache_dir(&files)).unwrap();
        assert!(!offline_materials_ready(&files), "credentials file missing");

        std::fs::write(credentials_file(&files), "{}").unwrap();
        assert!(offline_materials_ready(&files), "both materials present");

        cleanup(&files);
    }

    #[test]
    fn policy_active_gated_on_flag_and_materials() {
        let _guard = POLICY_TEST_LOCK.lock().unwrap();
        let files = temp_dir("policy");
        set_offline_cache_policy(false);

        // No materials -> inert even when requested.
        set_offline_cache_policy(true);
        assert!(!policy_active(&files), "materials missing, policy must be inert");

        // Materials present -> active.
        std::fs::create_dir_all(audio_cache_dir(&files)).unwrap();
        std::fs::write(credentials_file(&files), "{}").unwrap();
        assert!(policy_active(&files), "flag + materials -> active");

        // Flag off -> inert again.
        set_offline_cache_policy(false);
        assert!(!policy_active(&files), "flag off must deactivate");

        set_offline_cache_policy(false);
        cleanup(&files);
    }
    #[test]
    fn is_file_cached_checks_librespot_layout() {
        let files = temp_dir("filecheck");
        let audio = audio_cache_dir(&files);

        let id_hex = "abcdef0123456789abcdef0123456789abcdef01".to_owned();
        assert_eq!(id_hex.len(), 40);
        assert!(!is_file_cached(&files, &id_hex), "nothing written yet");

        let path = audio.join(&id_hex[0..2]).join(&id_hex[2..]);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"encrypted").unwrap();
        assert!(is_file_cached(&files, &id_hex));

        // Invalid inputs never match.
        assert!(!is_file_cached(&files, "not-hex-here"));
        assert!(!is_file_cached(&files, "ab"));

        cleanup(&files);
    }

    #[test]
    fn is_track_cached_uses_registry_and_fs() {
        let files = temp_dir("trackcheck");
        let audio = audio_cache_dir(&files);

        let track = "4cO3Wz5XYh9zXcD6lXmQk2".to_owned(); // spotify:track:<id>
        let file_id_hex = "0123456789abcdef0123456789abcdef01234567".to_owned();
        assert_eq!(is_track_cached(&files, &format!("spotify:track:{track}")), None, "unknown track is unverifiable");

        record_track_file(&track, &file_id_hex);
        assert_eq!(
            is_track_cached(&files, &format!("spotify:track:{track}")),
            Some(false),
            "mapped but file missing"
        );

        let path = audio.join(&file_id_hex[0..2]).join(&file_id_hex[2..]);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"encrypted").unwrap();
        assert_eq!(
            is_track_cached(&files, &format!("spotify:track:{track}")),
            Some(true),
            "mapped and file present"
        );

        // Context URIs are not single tracks -> unverifiable.
        assert_eq!(is_track_cached(&files, "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M"), None);

        cleanup(&files);
    }

    #[test]
    fn audio_cache_size_limit_prunes_oldest_and_keeps_credentials() {
        let files = temp_dir("limit");
        let audio_dir = audio_cache_dir(&files);
        let credentials = credentials_file(&files);

        // Credentials live in filesDir (outside the audio cache) and must
        // survive limiter pruning.
        std::fs::write(&credentials, "{}").unwrap();

        let cache = Cache::new(Some(&files), None, Some(&audio_dir), Some(1000)).unwrap();

        let a = FileId::from_raw(&[1u8; 20]);
        let b = FileId::from_raw(&[2u8; 20]);

        cache.save_file(a, &mut Cursor::new(vec![0u8; 700])).unwrap();
        std::thread::sleep(Duration::from_millis(20)); // distinct mtimes for LRU ordering
        cache.save_file(b, &mut Cursor::new(vec![0u8; 700])).unwrap();

        // 1400 bytes > 1000 limit: the oldest file (a) was pruned.
        assert!(cache.file(a).is_none(), "oldest file must be pruned");
        assert!(cache.file(b).is_some(), "newest file must survive");
        assert!(credentials.is_file(), "credentials must never be pruned");

        cleanup(&files);
    }

    #[test]
    fn offline_status_reports_policy_and_usage() {
        let _guard = POLICY_TEST_LOCK.lock().unwrap();
        let files = temp_dir("status");
        set_offline_cache_policy(false);
        set_audio_cache_size_limit(64 * 1024 * 1024);

        let status: serde_json::Value = serde_json::from_str(&offline_status(Some(&files), audio_cache_size_limit())).unwrap();
        assert_eq!(status["policyEnabled"], false);
        assert_eq!(status["policyActive"], false);
        assert_eq!(status["materialsReady"], false);
        assert_eq!(status["audioCacheSizeLimitBytes"], 64 * 1024 * 1024);

        std::fs::create_dir_all(audio_cache_dir(&files)).unwrap();
        std::fs::write(credentials_file(&files), "{}").unwrap();
        set_offline_cache_policy(true);

        let status: serde_json::Value = serde_json::from_str(&offline_status(Some(&files), audio_cache_size_limit())).unwrap();
        assert_eq!(status["policyEnabled"], true);
        assert_eq!(status["policyActive"], true);
        assert_eq!(status["materialsReady"], true);

        set_offline_cache_policy(false);
        cleanup(&files);
    }
}
