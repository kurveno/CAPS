use crate::music::track::{SOURCE_LOCAL, Track};
use serde::{Deserialize, Serialize};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

const MAX_PERSISTED_QUEUE: usize = 500;
pub const CHAT_FONT_MIN: u32 = 12;
pub const CHAT_FONT_MAX: u32 = 28;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub opacity: u32,
    pub volume: u32,
    /// Scale of the capsule and its panel, in percent. It was called
    /// `island_size` before the app settled on "capsule"; the alias keeps state
    /// files written by those versions readable.
    #[serde(alias = "island_size")]
    pub capsule_size: u32,
    pub random_count: u32,
    pub active_tab: String,
    pub local_music_folder: String,
    pub language: String,
    /// Top-left of the window, in physical pixels, after the user dragged the
    /// capsule. `None` means "top centre of the primary display".
    pub window_position: Option<(f32, f32)>,
    /// Chat's client size in logical pixels, independent of the main capsule.
    pub chat_window_size: Option<(f32, f32)>,
    pub chat_font_size: u32,
    /// Latin/UI family override. `None` keeps the platform's own UI face.
    pub latin_font: Option<String>,
    /// Han family override. `None` keeps the platform's Han companion for the
    /// UI face, which is what makes mixed lines render as one typeface.
    pub han_font: Option<String>,
    /// What plays after the current track ends; see `mode::PlayOrder`.
    pub play_order: String,
    pub danmu_enabled: bool,
    pub danmu_room: String,
    pub danmu_proxy: String,
    pub danmu_requests: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    pub settings: AppSettings,
    pub queue: Vec<Track>,
    pub current_index: Option<usize>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            opacity: 92,
            volume: 100,
            capsule_size: 100,
            random_count: 50,
            active_tab: "search".to_string(),
            local_music_folder: String::new(),
            language: "en".to_string(),
            window_position: None,
            chat_window_size: None,
            chat_font_size: 14,
            latin_font: None,
            han_font: None,
            play_order: "all".to_string(),
            danmu_enabled: false,
            danmu_room: String::new(),
            danmu_proxy: String::new(),
            danmu_requests: true,
        }
    }
}

/// Cleans a family name coming from the state file. An empty or blank name
/// means "no override", so a hand-edited file cannot blank out the typeface.
fn normalized_family(family: Option<String>) -> Option<String> {
    family
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

impl AppSettings {
    fn normalized(mut self) -> Self {
        // The surface may be faded to nothing: the palette keeps the text white,
        // so the capsule stays readable over whatever is behind it. Only the
        // ends of the range are enforced.
        self.opacity = self.opacity.min(100);
        self.volume = self.volume.clamp(0, 100);
        self.capsule_size = self.capsule_size.clamp(85, 150);
        self.chat_font_size = self.chat_font_size.clamp(CHAT_FONT_MIN, CHAT_FONT_MAX);
        self.random_count = self.random_count.clamp(1, 999);
        if !matches!(self.active_tab.as_str(), "search" | "queue" | "settings") {
            self.active_tab = "search".to_string();
        }
        if !matches!(self.language.as_str(), "en" | "zh") {
            self.language = "en".to_string();
        }
        self.latin_font = normalized_family(self.latin_font);
        self.han_font = normalized_family(self.han_font);
        if !matches!(
            self.play_order.as_str(),
            "sequential" | "all" | "one" | "shuffle"
        ) {
            self.play_order = "all".to_string();
        }
        self
    }
}

impl AppState {
    pub fn normalized(mut self) -> Self {
        self.settings = self.settings.normalized();
        if self
            .current_index
            .is_some_and(|index| index >= self.queue.len())
        {
            self.current_index = None;
        }
        self
    }
}

pub fn load_state() -> AppState {
    let Some(path) = state_path() else {
        return AppState::default();
    };
    let Ok(bytes) = fs::read(&path) else {
        return AppState::default();
    };
    let text = String::from_utf8_lossy(strip_bom(&bytes));
    match serde_json::from_str::<AppState>(&text) {
        Ok(state) => state.normalized(),
        Err(err) => {
            log::error!("Could not read {}: {err}", path.display());
            // Keep the unreadable file. Hand-edited state (an editor that adds a
            // byte order mark, a half-written file) must not be silently
            // replaced by defaults, because the next save would erase the queue.
            let _ = fs::write(path.with_extension("invalid.json"), &bytes);
            AppState::default()
        }
    }
}

/// Editors on Windows like to prefix UTF-8 with a byte order mark, which
/// `serde_json` rejects outright. Stripping it here keeps a hand-edited
/// `state.json` from looking like a corrupt one.
fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)
}

pub fn save_state_parts(settings: AppSettings, queue: &[Track], current_index: Option<usize>) {
    let Some(path) = state_path() else {
        return;
    };
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let state = persisted_state(settings, queue, current_index);
    if let Ok(text) = serde_json::to_string_pretty(&state) {
        let _ = fs::write(path, text);
    }
}

fn persisted_state(
    settings: AppSettings,
    queue: &[Track],
    current_index: Option<usize>,
) -> AppState {
    let mut persisted_queue = Vec::with_capacity(queue.len().min(MAX_PERSISTED_QUEUE));
    let mut persisted_index = None;

    for (source_index, track) in queue.iter().enumerate() {
        if track.source == SOURCE_LOCAL {
            continue;
        }
        if persisted_queue.len() >= MAX_PERSISTED_QUEUE {
            break;
        }
        if current_index == Some(source_index) {
            persisted_index = Some(persisted_queue.len());
        }
        persisted_queue.push(track.to_owned());
    }

    AppState {
        settings: settings.normalized(),
        queue: persisted_queue,
        current_index: persisted_index,
    }
}

/// Files CAPS can rebuild at any time: streamed audio and the thumbnails it
/// extracted from local album art. Chat archives and settings are user data and
/// are deliberately not part of this.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheUsage {
    pub bytes: u64,
    pub files: u64,
}

/// What a clear removed, and how many files it had to leave behind because
/// they were open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheCleared {
    pub cleared: CacheUsage,
    pub skipped: u64,
}

fn cache_dirs() -> Vec<PathBuf> {
    let Some(cover) = cover_cache_path() else {
        return Vec::new();
    };
    match song_cache_path() {
        Some(songs) => vec![songs, cover],
        None => vec![cover],
    }
}

pub fn cache_usage() -> CacheUsage {
    usage_of(&cache_dirs())
}

fn usage_of(dirs: &[PathBuf]) -> CacheUsage {
    let mut usage = CacheUsage::default();
    for dir in dirs {
        add_dir_usage(dir, &mut usage);
    }
    usage
}

fn add_dir_usage(dir: &std::path::Path, usage: &mut CacheUsage) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_dir() {
            add_dir_usage(&path, usage);
        } else {
            usage.bytes += metadata.len();
            usage.files += 1;
        }
    }
}

/// Deletes every cached file except `keep`, which is the audio still in use by
/// the track that is playing: deleting it would cut that track off mid-play.
///
/// Files another process or the media downloader still holds open are skipped
/// rather than failing the whole clear.
pub fn clear_cache(keep: Option<&std::path::Path>) -> Result<CacheCleared, String> {
    let dirs = cache_dirs();
    if dirs.is_empty() {
        return Err("Cache path is not available.".to_string());
    }
    Ok(clear_dirs(&dirs, keep))
}

fn clear_dirs(dirs: &[PathBuf], keep: Option<&std::path::Path>) -> CacheCleared {
    let mut result = CacheCleared::default();
    for dir in dirs {
        clear_dir(dir, keep, &mut result);
    }
    result
}

fn clear_dir(dir: &std::path::Path, keep: Option<&std::path::Path>, result: &mut CacheCleared) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if keep.is_some_and(|keep| keep == path) {
            result.skipped += 1;
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_dir() {
            let mut inner = CacheCleared::default();
            clear_dir(&path, keep, &mut inner);
            result.cleared.bytes += inner.cleared.bytes;
            result.cleared.files += inner.cleared.files;
            result.skipped += inner.skipped;
            // An emptied directory is tidier than one left with nothing in it.
            let _ = fs::remove_dir(&path);
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => {
                result.cleared.bytes += metadata.len();
                result.cleared.files += 1;
            }
            // The file is not ours to remove right now; it can be cleared next
            // time instead of failing the whole operation.
            Err(_) => result.skipped += 1,
        }
    }
}

pub fn song_cache_file(source: &str, id: &str) -> Option<PathBuf> {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    id.hash(&mut hasher);
    Some(song_cache_path()?.join(format!("{:016x}.audio", hasher.finish())))
}

pub fn cover_cache_path() -> Option<PathBuf> {
    Some(app_dir()?.join("cover-cache"))
}

fn app_dir() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())?;
    Some(base.join("CAPS"))
}

fn state_path() -> Option<PathBuf> {
    Some(app_dir()?.join("state.json"))
}

fn song_cache_path() -> Option<PathBuf> {
    Some(app_dir()?.join("song-cache"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_leave_live_chat_disconnected() {
        let settings: AppSettings = serde_json::from_str(r#"{"language":"zh"}"#).unwrap();
        assert!(!settings.danmu_enabled);
        assert!(settings.danmu_room.is_empty());
        assert!(settings.danmu_proxy.is_empty());
        assert_eq!(settings.chat_window_size, None);
        assert_eq!(settings.chat_font_size, 14);
    }

    #[test]
    fn chat_size_and_font_are_saved_independently_of_the_capsule() {
        let settings = AppSettings {
            chat_window_size: Some((640., 720.)),
            chat_font_size: 22,
            capsule_size: 120,
            ..AppSettings::default()
        };
        let restored: AppSettings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        let restored = restored.normalized();
        assert_eq!(restored.chat_window_size, Some((640., 720.)));
        assert_eq!(restored.chat_font_size, 22);
        assert_eq!(restored.capsule_size, 120);
        assert_eq!(
            AppSettings {
                chat_font_size: 0,
                ..settings.clone()
            }
            .normalized()
            .chat_font_size,
            CHAT_FONT_MIN
        );
        assert_eq!(
            AppSettings {
                chat_font_size: 200,
                ..settings
            }
            .normalized()
            .chat_font_size,
            CHAT_FONT_MAX
        );
    }

    #[test]
    fn remembers_live_room_mode_proxy_and_request_choice() {
        let settings = AppSettings {
            danmu_enabled: true,
            danmu_room: "1747113738".into(),
            danmu_proxy: "http://127.0.0.1:10808".into(),
            danmu_requests: false,
            ..AppSettings::default()
        };
        let restored: AppSettings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        let restored = restored.normalized();
        assert!(restored.danmu_enabled);
        assert_eq!(restored.danmu_room, settings.danmu_room);
        assert_eq!(restored.danmu_proxy, settings.danmu_proxy);
        assert!(!restored.danmu_requests);
    }

    /// A directory of this test only, removed when the test ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "caps-cache-test-{name}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn file(&self, name: &str, bytes: usize) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, vec![0u8; bytes]).unwrap();
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn cache_size_counts_every_cached_file() {
        let audio = Scratch::new("size-audio");
        let covers = Scratch::new("size-covers");
        audio.file("one.audio", 100);
        covers.file("one.png", 40);
        covers.file("two.png", 2);
        let usage = usage_of(&[audio.0.clone(), covers.0.clone()]);
        assert_eq!(usage, CacheUsage { bytes: 142, files: 3 });
        // A directory that does not exist is not an error: it just adds nothing.
        let missing = usage_of(&[audio.0.join("absent")]);
        assert_eq!(missing, CacheUsage::default());
    }

    #[test]
    fn clearing_removes_cache_files_but_keeps_the_playing_audio() {
        let audio = Scratch::new("clear-audio");
        let covers = Scratch::new("clear-covers");
        let playing = audio.file("playing.audio", 10);
        audio.file("old.audio", 20);
        covers.file("cover.png", 5);
        let cleared = clear_dirs(&[audio.0.clone(), covers.0.clone()], Some(&playing));
        assert_eq!(cleared.cleared, CacheUsage { bytes: 25, files: 2 });
        assert_eq!(cleared.skipped, 1);
        assert!(playing.is_file(), "the playing track keeps its cache");
        assert!(!audio.0.join("old.audio").exists());
        assert!(!covers.0.join("cover.png").exists());
    }

    #[test]
    fn a_second_clear_finds_nothing_left() {
        let audio = Scratch::new("clear-twice");
        audio.file("one.audio", 8);
        assert_eq!(clear_dirs(&[audio.0.clone()], None).cleared.files, 1);
        assert_eq!(clear_dirs(&[audio.0.clone()], None).cleared.files, 0);
    }
}
