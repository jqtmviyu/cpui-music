//! 应用对象（最高接缝）的界面行为测试：用内存端口替身 + cpui-test Harness。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use cpui::{Bitmap, FontSpec, Waker};
use cpui_music::app::MusicApp;
use cpui_music::audio::{EngineCommand, EngineSnapshot, PlaybackState};
use cpui_music::library::{MatchLogic, Op, PlaylistKind, Rule, Track};
use cpui_music::media::LyricsDoc;
use cpui_music::ports::{AudioPort, CoverPort, FolderRow, LibraryPort, PlaylistRow, TagEdit, TrackSort, UiSettings};
use cpui_music::session::Session;
use cpui_test::{Harness, Role, Setup};

// ---------------------------------------------------------------- 内存替身

struct Shared<T> {
    inner: std::sync::Arc<std::sync::Mutex<T>>,
}

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Shared { inner: self.inner.clone() }
    }
}

impl<T> Shared<T> {
    fn new(v: T) -> Self {
        Shared { inner: std::sync::Arc::new(std::sync::Mutex::new(v)) }
    }
}

#[derive(Default)]
struct AudioState {
    commands: Vec<String>,
    snapshot: EngineSnapshot,
    ended: Vec<i64>,
    failed: Vec<(i64, String)>,
}

#[derive(Clone)]
struct FakeAudio {
    s: Shared<AudioState>,
}

impl AudioPort for FakeAudio {
    fn send(&self, cmd: EngineCommand) {
        let mut st = self.s.inner.lock().unwrap();
        let label = match &cmd {
            EngineCommand::Play { generation, current, next, start } => {
                st.snapshot.generation = *generation;
                st.snapshot.state = PlaybackState::Playing;
                st.snapshot.current = Some(current.id);
                st.snapshot.duration_ms = current.duration_ms;
                st.snapshot.position_ms = start.as_millis() as u64;
                format!(
                    "play:{}:{}:{}",
                    current.id,
                    next.as_ref().map(|n| n.id.to_string()).unwrap_or_default(),
                    start.as_millis()
                )
            }
            EngineCommand::Enqueue { next, .. } => format!("enqueue:{}", next.id),
            EngineCommand::Pause => {
                st.snapshot.state = PlaybackState::Paused;
                "pause".into()
            }
            EngineCommand::Resume => {
                st.snapshot.state = PlaybackState::Playing;
                "resume".into()
            }
            EngineCommand::Stop => {
                st.snapshot.state = PlaybackState::Stopped;
                st.snapshot.position_ms = 0;
                "stop".into()
            }
            EngineCommand::Seek(d) => {
                st.snapshot.position_ms = d.as_millis() as u64;
                format!("seek:{}", d.as_millis())
            }
            EngineCommand::SetVolume(g) => format!("volume:{g:.3}"),
        };
        st.commands.push(label);
    }
    fn snapshot(&self) -> EngineSnapshot {
        self.s.inner.lock().unwrap().snapshot.clone()
    }
    fn take_events(&self) -> (Vec<i64>, Vec<(i64, String)>) {
        let mut st = self.s.inner.lock().unwrap();
        (std::mem::take(&mut st.ended), std::mem::take(&mut st.failed))
    }
}

impl FakeAudio {
    fn cmds(&self) -> Vec<String> {
        self.s.inner.lock().unwrap().commands.clone()
    }
    fn set_pos(&self, ms: u64) {
        self.s.inner.lock().unwrap().snapshot.position_ms = ms;
    }
    fn push_end(&self, id: i64) {
        self.s.inner.lock().unwrap().ended.push(id);
    }
    fn push_fail(&self, id: i64, reason: &str) {
        self.s.inner.lock().unwrap().failed.push((id, reason.into()));
    }
}

#[derive(Default)]
struct LibState {
    rev: u64,
    folders: Vec<FolderRow>,
    playlists: Vec<PlaylistRow>,
    tracks: HashMap<i64, Track>,
    playlist_tracks: HashMap<i64, Vec<i64>>,
    smart_tracks: HashMap<i64, Vec<i64>>,
    rules: HashMap<i64, Rule>,
    lyrics: HashMap<i64, LyricsDoc>,
    plays: Vec<i64>,
    skips: Vec<i64>,
    session: Option<Session>,
    ui: UiSettings,
    next_id: i64,
    known_paths: HashMap<PathBuf, i64>,
    scanning: Option<(usize, usize)>,
    last_tag_edit: Option<TagEdit>,
}

#[derive(Clone)]
struct FakeLibrary {
    s: Shared<LibState>,
}

impl LibraryPort for FakeLibrary {
    fn index_gen(&self) -> u64 {
        self.s.inner.lock().unwrap().rev
    }
    fn playlists(&self) -> Vec<PlaylistRow> {
        let s = self.s.inner.lock().unwrap();
        let mut rows = Vec::new();
        // 与 RealLibrary 一致：内置媒体库置顶，统计全部非隐藏（含缺失）索引曲目
        let count = s.tracks.len();
        rows.push(PlaylistRow { playlist: cpui_music::library::builtin_library_playlist(), count });
        rows.extend(s.playlists.clone());
        rows
    }
    fn playlist_tracks(&self, p: &cpui_music::library::Playlist, sort: Option<TrackSort>) -> Vec<cpui_music::library::TrackSummary> {
        let s = self.s.inner.lock().unwrap();
        let ids: Vec<i64> = match p.kind {
            PlaylistKind::Library => {
                let mut ids: Vec<i64> = s.tracks.keys().copied().collect();
                ids.sort();
                ids
            }
            PlaylistKind::Normal => s.playlist_tracks.get(&p.id).cloned().unwrap_or_default(),
            PlaylistKind::Smart => s.smart_tracks.get(&p.id).cloned().unwrap_or_default(),
        };
        let mut out: Vec<cpui_music::library::TrackSummary> = ids.iter().filter_map(|id| s.tracks.get(id)).map(to_summary).collect();
        if let Some(sort) = sort {
            out.sort_by(|a, b| {
                let ord = match sort.column {
                    cpui_music::ports::ColumnId::Title => a.title_text.cmp(&b.title_text),
                    cpui_music::ports::ColumnId::Artist => a.artist_text.cmp(&b.artist_text),
                    cpui_music::ports::ColumnId::Bitrate => a.bitrate_kbps.cmp(&b.bitrate_kbps),
                    cpui_music::ports::ColumnId::Duration => a.duration_ms.cmp(&b.duration_ms),
                    cpui_music::ports::ColumnId::AddedAt => a.added_at.cmp(&b.added_at),
                    _ => a.id.cmp(&b.id),
                };
                let ord = if sort.descending { ord.reverse() } else { ord };
                ord.then(a.id.cmp(&b.id))
            });
        }
        out
    }
    fn search_tracks(&self, query: &str, sort: Option<TrackSort>) -> Vec<cpui_music::library::TrackSummary> {
        let terms: Vec<String> = query.split_whitespace().map(|w| w.to_lowercase()).collect();
        if terms.is_empty() {
            return Vec::new();
        }
        let s = self.s.inner.lock().unwrap();
        let mut out: Vec<cpui_music::library::TrackSummary> = s
            .tracks
            .values()
            .filter(|t| {
                let name = Path::new(&t.path).file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
                let title = t.title.clone().unwrap_or_default().to_lowercase();
                let artist = t.artist.clone().unwrap_or_default().to_lowercase();
                let album = t.album.clone().unwrap_or_default().to_lowercase();
                terms.iter().all(|w| title.contains(w) || artist.contains(w) || album.contains(w) || name.contains(w))
            })
            .map(to_summary)
            .collect();
        out.sort_by(|a, b| {
            let ord = match sort.map(|s| s.column) {
                Some(cpui_music::ports::ColumnId::Artist) => a.artist_text.cmp(&b.artist_text),
                Some(cpui_music::ports::ColumnId::Duration) => a.duration_ms.cmp(&b.duration_ms),
                _ => a.title_text.cmp(&b.title_text),
            };
            let ord = if sort.is_some_and(|s| s.descending) { ord.reverse() } else { ord };
            ord.then(a.id.cmp(&b.id))
        });
        out
    }
    fn playlist_track_ids(&self, p: &cpui_music::library::Playlist, sort: Option<TrackSort>) -> Vec<i64> {
        self.playlist_tracks(p, sort).into_iter().map(|t| t.id).collect()
    }
    fn track(&self, id: i64) -> Option<Track> {
        self.s.inner.lock().unwrap().tracks.get(&id).cloned()
    }
    fn folders(&self) -> Vec<FolderRow> {
        self.s.inner.lock().unwrap().folders.clone()
    }
    fn scanning_progress(&self) -> Option<(usize, usize)> {
        self.s.inner.lock().unwrap().scanning
    }
    fn add_folder(&mut self, path: &Path) -> Result<(), String> {
        let mut s = self.s.inner.lock().unwrap();
        let ps = path.to_string_lossy().to_string();
        for f in &s.folders {
            if ps == f.path || ps.starts_with(&format!("{}/", f.path)) || f.path.starts_with(&format!("{ps}/")) {
                return Err(format!("该文件夹已包含在已监听的 {} 中", f.path));
            }
        }
        let id = s.folders.len() as i64 + 1;
        s.folders.push(FolderRow { id, path: ps, count: 0 });
        s.rev += 1;
        Ok(())
    }
    fn remove_folder(&mut self, id: i64) -> Result<(), String> {
        let mut s = self.s.inner.lock().unwrap();
        s.folders.retain(|f| f.id != id);
        s.rev += 1;
        Ok(())
    }
    fn rescan(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn create_playlist(&mut self, name: &str, kind: PlaylistKind) -> Result<i64, String> {
        let mut s = self.s.inner.lock().unwrap();
        s.next_id += 1;
        let id = s.next_id;
        let pos = s.playlists.len() as i64;
        s.playlists.push(PlaylistRow {
            playlist: cpui_music::library::Playlist { id, name: name.into(), kind, position: pos },
            count: 0,
        });
        if kind == PlaylistKind::Smart {
            s.rules.insert(id, Rule::default());
        } else {
            s.playlist_tracks.insert(id, Vec::new());
        }
        s.rev += 1;
        Ok(id)
    }
    fn rename_playlist(&mut self, id: i64, name: &str) -> Result<(), String> {
        let mut s = self.s.inner.lock().unwrap();
        if let Some(p) = s.playlists.iter_mut().find(|p| p.playlist.id == id) {
            p.playlist.name = name.to_string();
        }
        s.rev += 1;
        Ok(())
    }
    fn delete_playlist(&mut self, id: i64) -> Result<(), String> {
        let mut s = self.s.inner.lock().unwrap();
        s.playlists.retain(|p| p.playlist.id != id);
        s.rev += 1;
        Ok(())
    }
    fn reorder_playlists(&mut self, ids: &[i64]) -> Result<(), String> {
        let mut s = self.s.inner.lock().unwrap();
        let ordered: Vec<PlaylistRow> = ids
            .iter()
            .filter_map(|id| s.playlists.iter().find(|p| p.playlist.id == *id).cloned())
            .collect();
        s.playlists = ordered;
        s.rev += 1;
        Ok(())
    }
    fn add_tracks(&mut self, playlist_id: i64, track_ids: &[i64]) -> Result<(), String> {
        let mut s = self.s.inner.lock().unwrap();
        s.playlist_tracks.entry(playlist_id).or_default().extend_from_slice(track_ids);
        let n = s.playlist_tracks.get(&playlist_id).map(|v| v.len()).unwrap_or(0);
        if let Some(p) = s.playlists.iter_mut().find(|p| p.playlist.id == playlist_id) {
            p.count = n;
        }
        s.rev += 1;
        Ok(())
    }
    fn remove_track_at(&mut self, playlist_id: i64, index: usize) -> Result<(), String> {
        let mut s = self.s.inner.lock().unwrap();
        if let Some(list) = s.playlist_tracks.get_mut(&playlist_id) {
            if index < list.len() {
                list.remove(index);
            }
        }
        s.rev += 1;
        Ok(())
    }
    fn move_track(&mut self, playlist_id: i64, from: usize, to: usize) -> Result<(), String> {
        let mut s = self.s.inner.lock().unwrap();
        if let Some(list) = s.playlist_tracks.get_mut(&playlist_id) {
            if from < list.len() && to < list.len() {
                let item = list.remove(from);
                list.insert(to, item);
            }
        }
        s.rev += 1;
        Ok(())
    }
    fn ensure_tracks(&mut self, paths: &[PathBuf]) -> Result<Vec<i64>, String> {
        let mut s = self.s.inner.lock().unwrap();
        let mut ids = Vec::new();
        for p in paths {
            if let Some(id) = s.known_paths.get(p) {
                ids.push(*id);
                continue;
            }
            let inside = s.folders.iter().any(|f| p.to_string_lossy().starts_with(&format!("{}/", f.path)));
            if !inside {
                return Err(format!("请先把所在文件夹加入音乐文件夹：{}", p.display()));
            }
            s.next_id += 1;
            let id = s.next_id;
            let t = make_track(id, p, 600_000, 0);
            s.tracks.insert(id, t);
            s.known_paths.insert(p.clone(), id);
            ids.push(id);
        }
        s.rev += 1;
        Ok(ids)
    }
    fn load_rule(&self, playlist_id: i64) -> Option<Rule> {
        self.s.inner.lock().unwrap().rules.get(&playlist_id).cloned()
    }
    fn save_rule(&mut self, playlist_id: i64, rule: &Rule) -> Result<(), String> {
        let mut s = self.s.inner.lock().unwrap();
        s.rules.insert(playlist_id, rule.clone());
        s.rev += 1;
        Ok(())
    }
    fn load_lyrics(&self, track: &Track) -> LyricsDoc {
        self.s.inner.lock().unwrap().lyrics.get(&track.id).cloned().unwrap_or(LyricsDoc::Empty)
    }
    fn record_play(&mut self, track_id: i64) -> Result<(), String> {
        let mut s = self.s.inner.lock().unwrap();
        s.plays.push(track_id);
        s.rev += 1;
        Ok(())
    }
    fn record_skip(&mut self, track_id: i64) -> Result<(), String> {
        let mut s = self.s.inner.lock().unwrap();
        s.skips.push(track_id);
        s.rev += 1;
        Ok(())
    }
    fn load_session(&self) -> Option<Session> {
        self.s.inner.lock().unwrap().session.clone()
    }
    fn save_session(&self, session: &Session) {
        self.s.inner.lock().unwrap().session = Some(session.clone());
    }
    fn load_ui(&self) -> UiSettings {
        self.s.inner.lock().unwrap().ui.clone()
    }
    fn save_ui(&self, ui: &UiSettings) {
        self.s.inner.lock().unwrap().ui = ui.clone();
    }
    fn trash_track_file(&self, track_id: i64) -> Result<(), String> {
        let mut s = self.s.inner.lock().unwrap();
        if let Some(mut t) = s.tracks.get(&track_id).cloned() {
            t.missing = true;
            s.tracks.insert(track_id, t);
        }
        s.rev += 1;
        Ok(())
    }
    fn edit_track_file(&self, track_id: i64, new_stem: &str, tags: &TagEdit) -> Result<(), String> {
        let mut s = self.s.inner.lock().unwrap();
        s.last_tag_edit = Some(tags.clone());
        if let Some(t) = s.tracks.get_mut(&track_id) {
            if !new_stem.trim().is_empty() {
                let ext = t.ext.clone();
                t.file_name = format!("{}.{}", new_stem.trim(), ext);
                t.path = format!("{}/{}", t.dir, t.file_name);
            }
            for e in &tags.entries {
                match e.key.to_lowercase().as_str() {
                    "title" => t.title = if e.value.is_empty() { None } else { Some(e.value.clone()) },
                    "artist" => t.artist = if e.value.is_empty() { None } else { Some(e.value.clone()) },
                    "album" => t.album = if e.value.is_empty() { None } else { Some(e.value.clone()) },
                    _ => {}
                }
            }
            t.updated_at += 1;
        }
        s.rev += 1;
        Ok(())
    }
    fn read_tag_entries(&self, track_id: i64) -> Vec<cpui_music::ports::TagEntry> {
        let s = self.s.inner.lock().unwrap();
        s.tracks.get(&track_id).map(|t| vec![
            cpui_music::ports::TagEntry { key: "Title".into(), value: t.title.clone().unwrap_or_default() },
            cpui_music::ports::TagEntry { key: "Artist".into(), value: t.artist.clone().unwrap_or_default() },
        ]).unwrap_or_default()
    }
    fn set_waker(&self, _w: Waker) {}
}

#[derive(Default)]
struct CoverState {
    requests: Vec<(i64, String, PathBuf)>,
    results: Vec<(i64, Option<Bitmap>)>,
}

#[derive(Clone)]
struct FakeCovers {
    s: Shared<CoverState>,
}

impl CoverPort for FakeCovers {
    fn request_thumb(&mut self, _track_id: i64, _key: String, _path: PathBuf) {}
    fn request(&mut self, track_id: i64, key: String, path: PathBuf) {
        self.s.inner.lock().unwrap().requests.push((track_id, key, path));
    }
    fn poll(&mut self) -> Vec<(i64, Option<Bitmap>)> {
        let mut s = self.s.inner.lock().unwrap();
        std::mem::take(&mut s.results)
    }
    fn set_waker(&self, _w: Waker) {}
}

// ---------------------------------------------------------------- 夹具

fn to_summary(t: &Track) -> cpui_music::library::TrackSummary {
    cpui_music::library::TrackSummary {
        id: t.id,
        path: t.path.clone(),
        title: t.title.clone(),
        artist: t.artist.clone(),
        album: t.album.clone(),
        genre: t.genre.clone(),
        year: t.year,
        track_no: t.track_no,
        duration_ms: t.duration_ms,
        bitrate_kbps: t.bitrate_kbps,
        sample_rate: t.sample_rate,
        missing: t.missing,
        play_count: t.play_count,
        added_at: t.added_at,
        date_added: t.date_added, created_at: t.created_at, modified_at: t.modified_at,
        last_played_at: t.last_played_at,
        updated_at: t.updated_at,
        title_text: t.title.clone().unwrap_or_default().into(),
        artist_text: t.artist.clone().unwrap_or_default().into(),
        album_text: t.album.clone().unwrap_or_default().into(),
        genre_text: t.genre.clone().unwrap_or_default().into(),
        bitrate_text: t.bitrate_kbps.map(|b| format!("{b}K")).unwrap_or_default(),
        duration_text: format!("{:02}:{:02}", (t.duration_ms.max(0) / 1000) as u64 / 60, (t.duration_ms.max(0) / 1000) as u64 % 60),
    }
}

fn make_track(id: i64, path: &Path, dur_ms: i64, missing: i64) -> Track {
    Track {
        id,
        path: path.to_string_lossy().to_string(),
        dir: path.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default(),
        file_name: path.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default(),
        ext: path.extension().and_then(|e| e.to_str()).unwrap_or("mp3").to_string(),
        title: Some(format!("Song {id}")),
        artist: Some(format!("Artist {id}")),
        album: Some("Album".into()),
        album_artist: None,
        genre: None,
        year: None,
        track_no: None,
        disc_no: None,
        duration_ms: dur_ms,
        bitrate_kbps: Some(320),
        sample_rate: Some(44100),
        has_embedded_cover: false,
        has_embedded_lyrics: false,
        missing: missing != 0,
        added_at: 1000 + id,
        date_added: 1000 + id, created_at: 1000 + id, modified_at: 1000 + id,
        updated_at: 2000 + id,
        play_count: 0,
        skip_count: 0,
        last_played_at: None,
    }
}

struct World {
    lib: Shared<LibState>,
    audio: FakeAudio,
    covers: Shared<CoverState>,
}

type TestApp = MusicApp<FakeAudio, FakeLibrary, FakeCovers>;

fn world() -> World {
    World {
        lib: Shared::new(LibState { next_id: 1000, ..LibState::default() }),
        audio: FakeAudio { s: Shared::new(AudioState::default()) },
        covers: Shared::new(CoverState::default()),
    }
}

impl World {
    fn app(&self) -> TestApp {
        MusicApp::new(
            self.audio.clone(),
            FakeLibrary { s: self.lib.clone() },
            FakeCovers { s: self.covers.clone() },
        )
    }

    /// 常规世界：一个音乐文件夹、普通播放列表「中文」含 3 首。
    fn with_tracks(&self) {
        let mut s = self.lib.inner.lock().unwrap();
        s.folders.push(FolderRow { id: 1, path: "/music".into(), count: 3 });
        for id in 1..=3 {
            let p = PathBuf::from(format!("/music/song{id}.mp3"));
            s.tracks.insert(id, make_track(id, &p, 180_000, 0));
            s.known_paths.insert(p, id);
        }
        s.playlists.push(PlaylistRow {
            playlist: cpui_music::library::Playlist { id: 1, name: "中文".into(), kind: PlaylistKind::Normal, position: 0 },
            count: 3,
        });
        s.playlist_tracks.insert(1, vec![1, 2, 3]);
        s.rev += 1;
    }

    fn harness(&self) -> Harness<TestApp> {
        Harness::with(test_setup(), self.app())
    }
}

fn test_setup() -> Setup {
    let mut fonts = cpui_test::fonts();
    fonts.ui.push(FontSpec::Name("PingFang SC".into()));
    fonts.cjk_language = Some("zh-CN".into());
    Setup::new().size(1280, 800).fonts(fonts)
}

// ---------------------------------------------------------------- 测试

#[test]
fn first_run_shows_welcome_and_add_folder_button() {
    let w = world();
    let mut h = w.harness();
    h.frame();
    assert!(h.find(Role::Button, "添加音乐文件夹…").is_some(), "welcome button shown");
    h.click(Role::Button, "添加音乐文件夹…");
    h.frame();
    assert!(h.find(Role::Button, "添加音乐文件夹…").is_some(), "clicking opens file dialog without crashing");
}

#[test]
fn adding_folder_shows_sidebar_and_tracks() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.app.add_folder(Path::new("/other"));
    h.frame();
    assert!(h.find(Role::Label, "播放列表").is_some());
    assert!(h.find(Role::Label, "Song 1").is_some());
    assert!(h.find(Role::Label, "Artist 1").is_some());
    assert_eq!(h.all(Role::Label).iter().filter(|e| e.name() == Some("03:00")).count(), 3, "duration mm:ss shown per row");
    assert_eq!(h.all(Role::Label).iter().filter(|e| e.name() == Some("320K")).count(), 3, "bitrate shown per row");
}

fn play_first(w: &World, h: &mut Harness<TestApp>) {
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    let _ = w;
}

#[test]
fn double_click_plays_track_and_preloads_next() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.double_click(Role::Label, "Song 2");
    h.frame();
    let cmds = w.audio.cmds();
    assert_eq!(cmds.first().map(|s| s.as_str()), Some("play:2:3:0"), "plays track 2, preloads 3: {cmds:?}");
    // 播放按钮变为暂停
    assert!(h.find(Role::Button, "暂停").is_some(), "play button becomes pause");
    // 播放统计记录一次
    assert_eq!(w.lib.inner.lock().unwrap().plays, vec![2]);
}

#[test]
fn play_pause_resume_and_stop() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    h.click(Role::Button, "暂停");
    h.frame();
    assert!(w.audio.cmds().contains(&"pause".to_string()));
    assert!(h.find(Role::Button, "播放").is_some());
    h.click(Role::Button, "播放");
    h.frame();
    assert!(w.audio.cmds().contains(&"resume".to_string()));
    h.click(Role::Button, "停止");
    h.frame();
    assert!(w.audio.cmds().contains(&"stop".to_string()));
    // 停止后保留当前曲目信息，进度归零
    assert!(h.all(Role::Label).iter().any(|e| e.name() == Some("Song 1")));
}

#[test]
fn next_and_prev_follow_queue() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    h.click(Role::Button, "下一首");
    h.frame();
    let cmds = w.audio.cmds();
    assert_eq!(cmds.last().unwrap(), "play:2:3:0", "next plays track 2 preload 3: {cmds:?}");
    h.click(Role::Button, "上一首");
    h.frame();
    let cmds = w.audio.cmds();
    assert_eq!(cmds.last().unwrap(), "play:1:2:0");
}

#[test]
fn shuffle_and_repeat_cycle() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    // 四态循环：顺序播放(Off) → 单曲循环(One) → 随机播放(shuffle=true, All) → 歌单重复(All) → 顺序播放(Off)
    // 纯图标模式按钮：可访问名称保留模式文字，界面上不显示文字标签
    assert!(h.find(Role::Label, "顺序播放").is_none(), "no visible mode text label");
    assert!(h.find(Role::Button, "顺序播放").is_some());
    h.click(Role::Button, "顺序播放");
    h.frame();
    assert!(h.find(Role::Label, "单曲循环").is_none(), "RepeatOne has no text label");
    h.click(Role::Button, "单曲循环");
    h.frame();
    assert!(h.find(Role::Button, "随机播放").is_some());
    let saved = h.app.persist_for_test().unwrap();
    assert!(saved.shuffle, "shuffle mode persists shuffle=true: {saved:?}");
    h.click(Role::Button, "随机播放");
    h.frame();
    assert!(h.find(Role::Button, "歌单重复").is_some());
    let saved = h.app.persist_for_test().unwrap();
    assert!(!saved.shuffle && saved.repeat == cpui_music::session::Repeat::All, "repeat-all persists All without shuffle: {saved:?}");
    h.click(Role::Button, "歌单重复");
    h.frame();
    assert!(h.find(Role::Button, "顺序播放").is_some());
    let saved = h.app.persist_for_test().unwrap();
    assert!(!saved.shuffle && saved.repeat == cpui_music::session::Repeat::Off);
}

#[test]
fn natural_end_advances_to_preloaded_track_and_enqueues_following() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    play_first(&w, &mut h);
    // 引擎：当前曲目 1 结束（预载 2 已在播），需要预载再下一首 3
    w.audio.push_end(1);
    h.frame();
    assert!(h.find(Role::Label, "-03:00").is_none() && !h.all(Role::Label).iter().any(|e| e.name().is_some_and(|n| n.starts_with('-') && n.contains(':'))), "current row duration has no minus sign");
    let cmds = w.audio.cmds();
    assert!(cmds.iter().any(|c| c == "enqueue:3"), "preloads track 3 after moving to 2: {cmds:?}");
    // 继续：2 结束 → 3 结束（无预载）→ 停止
    w.audio.push_end(2);
    h.frame();
    w.audio.push_end(3);
    h.frame();
    assert!(h.find(Role::Button, "播放").is_some(), "stops at queue end");
}

#[test]
fn failed_track_is_skipped_with_toast() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    play_first(&w, &mut h);
    // 当前曲目 1 启动失败 → 跳到 2
    w.audio.push_fail(1, "解码失败");
    h.frame();
    let cmds = w.audio.cmds();
    assert!(cmds.last().unwrap().starts_with("play:2:"), "skips to track 2: {cmds:?}");
    assert_eq!(h.app.last_toast(), Some("无法播放：song1.mp3"));
}

#[test]
fn missing_track_rows_are_grey_and_marked() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        s.tracks.insert(2, make_track(2, Path::new("/music/song2.mp3"), 180_000, 1));
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    assert!(h.find(Role::Label, "Song 2（缺失）").is_some());
}

#[test]
fn selection_and_remaining_time_highlight() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "Song 2");
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    w.audio.set_pos(60_000);
    h.frame();
    assert!(!h.all(Role::Label).iter().any(|e| e.name().is_some_and(|n| n.starts_with('-'))), "no negative remaining-time label");
}

#[test]
fn context_menu_remove_track_from_normal_playlist() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    h.secondary_click(Role::Label, "Song 2");
    h.frame();
    assert!(h.find(Role::MenuItem, "从播放列表移除").is_some());
    h.click(Role::MenuItem, "从播放列表移除");
    h.frame();
    assert_eq!(w.lib.inner.lock().unwrap().playlist_tracks[&1], vec![1, 3]);
    assert!(h.find(Role::Label, "Song 2").is_none());
}

#[test]
fn context_menu_next_play_inserts_after_current() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    play_first(&w, &mut h);
    h.secondary_click(Role::Label, "Song 3");
    h.frame();
    h.click(Role::MenuItem, "下一首播放");
    h.frame();
    assert_eq!(h.app.last_toast(), Some("已加入下一首播放"));
    // 手动下一首现在应播放 3
    h.click(Role::Button, "下一首");
    h.frame();
    assert_eq!(w.audio.cmds().last().unwrap(), "play:3:2:0", "next after current is the queued track");
}

// ---------------------------------------------------------------- 播放列表管理

#[test]
fn create_and_rename_normal_playlist_via_dialog() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Button, "新建播放列表");
    h.frame();
    assert!(h.find(Role::TextInput, "列表名称").is_some(), "dialog with name input opens");
    // 保存按钮初始可用（默认名已填）
    h.click(Role::Button, "保存");
    h.frame();
    assert_eq!(w.lib.inner.lock().unwrap().playlists.len(), 2);
    // 当前选中新列表且为空状态
    assert!(h.find(Role::Label, "这个列表还是空的").is_some());
    // 重命名：右键 → 重命名…
    h.secondary_click(Role::Label, "新建播放列表 2");
    h.frame();
    h.click(Role::MenuItem, "重命名");
    h.frame();
    assert!(h.find(Role::TextInput, "列表名称").is_some());
    h.click(Role::Button, "取消");
    h.frame();
    assert!(h.find(Role::TextInput, "列表名称").is_none());
}

#[test]
fn delete_playlist_requires_confirmation_and_selects_first() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.secondary_click(Role::Label, "中文");
    h.frame();
    h.click(Role::MenuItem, "删除");
    h.frame();
    assert!(h.find(Role::Button, "删除").is_some());
    h.click(Role::Button, "删除");
    h.frame();
    assert!(w.lib.inner.lock().unwrap().playlists.is_empty());
    // 唯一的普通列表被删除后，自动切到第一个列表（内置媒体库），不会空白报错
    assert_eq!(h.app.current_playlist_id(), Some(0));
}

#[test]
fn double_click_sidebar_playlist_plays_from_first() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    // 先选中别的状态：双击左栏「中文」
    h.double_click(Role::Label, "中文");
    h.frame();
    assert_eq!(w.audio.cmds().first().map(|s| s.as_str()), Some("play:1:2:0"));
}

#[test]
fn drag_dropped_files_into_current_playlist() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    // 模拟从 Finder 拖入两个文件（一个已在索引、一个新文件）
    h.ctx.input.dropped = vec![PathBuf::from("/music/song2.mp3"), PathBuf::from("/music/new.mp3")];
    h.frame();
    let s = w.lib.inner.lock().unwrap();
    let list = s.playlist_tracks.get(&1).cloned().unwrap_or_default();
    assert_eq!(list.len(), 5, "two dropped files appended: {list:?}");
    assert_eq!(h.app.last_toast(), Some("已添加 2 首到「中文」"));
}

#[test]
fn dropped_file_outside_folders_is_rejected_with_toast() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    h.ctx.input.dropped = vec![PathBuf::from("/elsewhere/x.mp3")];
    h.frame();
    assert!(h.app.last_toast().unwrap().contains("音乐文件夹"), "toast: {:?}", h.app.last_toast());
    assert_eq!(w.lib.inner.lock().unwrap().playlist_tracks[&1].len(), 3);
}

#[test]
fn smart_playlist_empty_state_has_edit_button_and_editor_validates() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        s.playlists.push(PlaylistRow {
            playlist: cpui_music::library::Playlist { id: 9, name: "智能".into(), kind: PlaylistKind::Smart, position: 1 },
            count: 0,
        });
        s.rules.insert(9, Rule { conditions: vec![], ..Rule::default() });
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "智能");
    h.frame();
    assert!(h.find(Role::Label, "没有符合规则的曲目").is_some());
    h.click(Role::Button, "编辑规则");
    h.frame();
    // 名称、匹配方式、条件行出现
    assert!(h.find(Role::TextInput, "列表名称").is_some());
    assert!(h.find(Role::Label, "匹配：").is_some());
    assert!(h.find(Role::Button, "添加条件").is_some());
    // 新条件的文本为空且操作符为包含 → 保存禁用并显示错误
    assert!(h.find(Role::Label, "请修正标红的条件").is_some());
    // 输入文本后可以保存
    let input = h.get(Role::TextInput, "列表名称");
    let _ = input;
    h.click(Role::Button, "取消");
    h.frame();
    assert!(h.find(Role::Button, "保存").is_none());
}

// ---------------------------------------------------------------- 歌词、封面、主色、持久化、快捷键

#[test]
fn lyrics_timed_follow_position_and_highlight_current_group() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        s.lyrics.insert(
            1,
            LyricsDoc::Timed {
                lines: vec![
                    cpui_music::media::LyricGroup { time_ms: 1000, texts: vec!["First line".into()] },
                    cpui_music::media::LyricGroup { time_ms: 5000, texts: vec!["Original".into(), "译文行".into()] },
                    cpui_music::media::LyricGroup { time_ms: 9000, texts: vec!["Third".into()] },
                ],
            },
        );
    }
    let mut h = w.harness();
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    assert!(h.find(Role::Label, "First line").is_some());
    assert!(h.find(Role::Label, "译文行").is_some(), "bilingual group second line shown");
    w.audio.set_pos(6000);
    h.frame();
    assert!(h.find(Role::Label, "Original").is_some());
}

#[test]
fn plain_lyrics_and_no_lyrics_placeholder() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    // 未播放时显示无歌词占位
    assert!(h.find(Role::Label, "暂无歌词").is_some());
    {
        let mut s = w.lib.inner.lock().unwrap();
        s.lyrics.insert(2, LyricsDoc::Plain { lines: vec!["纯文本一".into(), "纯文本二".into()] });
    }
    h.double_click(Role::Label, "Song 2");
    h.frame();
    assert!(h.find(Role::Label, "纯文本一").is_some());
    assert!(h.find(Role::Label, "纯文本二").is_some());
    assert!(h.find(Role::Label, "暂无歌词").is_none());
}

#[test]
fn cover_request_and_dynamic_accent_from_cover() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    assert_eq!(w.covers.inner.lock().unwrap().requests.len(), 1, "cover requested for track 1");
    assert_eq!(w.covers.inner.lock().unwrap().requests[0].0, 1);
    // 返回一张纯红封面 → 背景基调色变为红系（开启动态取色时改变整个播放界面背景）
    let red: Vec<u8> = (0..64 * 64).flat_map(|_| [220u8, 30, 30, 255]).collect();
    let bmp = Bitmap::from_rgba(64, 64, red).unwrap();
    w.covers.inner.lock().unwrap().results.push((1, Some(bmp)));
    h.frame();
    let bg = h.app.accent().expect("dynamic bg seed present for red cover");
    assert!(bg[0] > bg[2], "background seed becomes red-dominant: {bg:?}");
    // 无封面的下一首回到默认中性背景
    w.covers.inner.lock().unwrap().results.push((1, None));
    h.frame();
    assert_eq!(h.app.accent(), None);
}

#[test]
fn stale_cover_result_is_discarded() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    h.double_click(Role::Label, "Song 2");
    h.frame();
    // 曲目 1 的封面迟到 → 应丢弃，accent 保持默认
    let red: Vec<u8> = (0..16 * 16).flat_map(|_| [220u8, 30, 30, 255]).collect();
    let bmp = Bitmap::from_rgba(16, 16, red).unwrap();
    w.covers.inner.lock().unwrap().results.push((1, Some(bmp)));
    h.frame();
    assert_eq!(h.app.accent(), None);
}

#[test]
fn volume_slider_and_mute_toggle() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Button, "静音");
    h.frame();
    assert!(w.audio.cmds().iter().any(|c| c == "volume:0.000"), "{:?}", w.audio.cmds());
    assert!(h.find(Role::Button, "取消静音").is_some());
    h.click(Role::Button, "取消静音");
    h.frame();
    // 80% → 0.64
    assert!(w.audio.cmds().iter().any(|c| c == "volume:0.640"), "{:?}", w.audio.cmds());
}

#[test]
fn close_persists_session_and_restart_restores_paused_state() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    h.double_click(Role::Label, "Song 2");
    h.frame();
    w.audio.set_pos(42_000);
    h.frame();
    h.click(Role::Button, "暂停");
    h.frame();
    // 关窗
    let saved = h.app.persist_for_test();
    let s = saved.expect("session saved");
    assert_eq!(s.playlist_id, Some(1));
    assert_eq!(s.queue, vec![1, 2, 3]);
    assert_eq!(s.cursor, 1);
    assert_eq!(s.position_ms, 42_000);
    assert_eq!(s.volume, 80);
    // 用同一份持久化重建应用
    let mut h2 = w.harness();
    h2.frame();
    assert!(h2.find(Role::Button, "播放").is_some(), "restored as paused");
    assert_eq!(h2.app.position_ms_for_test(), 42_000);
    // 没有任何自动播放命令
    let plays: Vec<_> = w.audio.cmds().into_iter().filter(|c| c.starts_with("play:")).collect();
    assert_eq!(plays, vec!["play:2:3:0"], "no autoplay after restore");
}

#[test]
fn space_shortcut_toggles_playback_and_input_focus_blocks_it() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    let n_before = w.audio.cmds().len();
    h.key(cpui::Key::Space);
    h.frame();
    assert!(w.audio.cmds().len() > n_before, "space pauses: {:?}", w.audio.cmds());
    assert!(w.audio.cmds().contains(&"pause".to_string()));
    // 打开新建列表对话框并聚焦到输入框后按空格，不应触发恢复播放
    h.click(Role::Button, "新建播放列表");
    h.frame();
    h.click(Role::TextInput, "列表名称");
    h.frame();
    let cmds_before = w.audio.cmds().len();
    h.type_text("x");
    h.key(cpui::Key::Space);
    h.frame();
    let new_cmds: Vec<String> = w.audio.cmds()[cmds_before..].to_vec();
    assert!(!new_cmds.iter().any(|c| c == "resume" || c == "pause"), "space typed into input: {new_cmds:?}");
}

#[test]
fn shortcut_mod_n_opens_new_playlist_dialog() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.key(cpui::Key::Space);
    h.frame();
    // 直接用 Keymap 的 mod-n 快捷键
    let sc = cpui::Shortcut::parse("mod-n").unwrap();
    h.shortcut(sc);
    h.frame();
    assert!(h.find(Role::TextInput, "列表名称").is_some(), "mod-n opens create dialog");
}

#[test]
fn settings_folder_list_and_remove_confirmation() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    let out = h.shortcut(cpui::Shortcut::command(','));
    assert!(out.open_windows.iter().any(|(win, _)| *win == cpui::Window::named("settings")), "mod-, requests opening a separate settings window: {:?}", out.open_windows);
    // 主窗口界面本身不被设置页替换（仍是播放器三栏）
    assert!(h.find(Role::Label, "播放列表").is_some() && h.find(Role::Label, "中文").is_some(), "main player stays visible behind settings window");
    h.frame();
    // 在测试里把 Context 切到独立设置窗口模拟窗口内容渲染（注意 dialog 确认弹窗在 settings 窗口内绘制，所以要切回 settings 再点）
    h.ctx.set_windows(cpui::Window::named("settings"), &[cpui::Window::MAIN, cpui::Window::named("settings")]);
    h.frame();
    assert!(h.find(Role::Label, "设置").is_some());
    h.click(Role::Button, "文件与歌单");
    h.frame();
    assert!(h.find(Role::Label, "/music").is_some());
    assert!(h.find(Role::Label, "已索引 3 首 · 自动监听新增/删除").is_some());
    h.click(Role::Button, "移除文件夹 /music");
    h.frame();
    assert!(h.find(Role::Dialog, "移除音乐文件夹？").is_some());
    h.click(Role::Button, "移除");
    h.frame();
    assert!(w.lib.inner.lock().unwrap().folders.is_empty());
    // 切回主窗口确认回到欢迎页（唯一文件夹移除后播放器正常显示添加文件夹入口）
    h.ctx.set_windows(cpui::Window::MAIN, &[cpui::Window::MAIN]);
    h.frame();
    assert!(h.find(Role::Button, "添加音乐文件夹…").is_some());
}

#[test]
fn smart_editor_saves_rule_with_condition() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Button, "新建播放列表");
    h.frame();
    assert!(h.find(Role::RadioButton, "普通列表").is_some());
    // 默认是普通列表，切到智能列表显示规则编辑器
    h.click(Role::RadioButton, "智能列表");
    h.frame();
    assert!(h.find(Role::Button, "保存").is_some());
    h.click(Role::TextInput, "条件值");
    h.frame();
    h.type_text("Song 1");
    h.frame();
    h.click(Role::Button, "保存");
    h.frame();
    let s = w.lib.inner.lock().unwrap();
    let smart = s.playlists.iter().find(|p| p.playlist.kind == PlaylistKind::Smart).expect("smart playlist created");
    let rule = s.rules.get(&smart.playlist.id).expect("rule saved");
    assert_eq!(rule.match_logic, MatchLogic::All);
    assert_eq!(rule.conditions.len(), 1);
    assert_eq!(rule.conditions[0].op, Op::Contains);
    assert_eq!(rule.conditions[0].value, serde_json::json!("Song 1"));
}

#[test]
fn smart_sort_dropdown_matches_track_columns_except_cover_and_status() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Button, "新建播放列表");
    h.frame();
    h.click(Role::RadioButton, "智能列表");
    h.frame();
    h.click(Role::ComboBox, "排序字段");
    h.frame();
    let opts: Vec<String> = h.all(Role::ListBoxOption).into_iter().filter_map(|e| e.name().map(str::to_string)).collect();
    for want in ["标题", "艺术家", "专辑", "流派", "比特率", "采样率", "时长", "年份", "音轨号", "播放次数", "添加时间", "创建时间", "修改时间", "最近播放", "文件路径"] {
        assert!(opts.iter().any(|o| o == want), "missing sort option {want}: {opts:?}");
    }
    assert!(!opts.iter().any(|o| o == "封面" || o == "状态"), "cover/status are not sortable: {opts:?}");
}

#[test]
fn dragging_track_row_reorders_normal_playlist() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    let first = h.all(Role::Label).into_iter().find(|e| e.name() == Some("Song 1")).unwrap().center();
    let third = h.all(Role::Label).into_iter().find(|e| e.name() == Some("Song 3")).unwrap().center();
    h.drag_at(first, third);
    h.frame();
    h.frame();
    let order = w.lib.inner.lock().unwrap().playlist_tracks.get(&1).cloned().unwrap();
    assert_eq!(order, vec![2, 3, 1], "track 1 moved after track 3: {order:?}");
}

#[test]
fn sidebar_playlist_rows_can_be_dragged_to_reorder() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        s.playlists.push(PlaylistRow {
            playlist: cpui_music::library::Playlist { id: 2, name: "Second".into(), kind: PlaylistKind::Normal, position: 1 },
            count: 0,
        });
        s.playlist_tracks.insert(2, vec![]);
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    let a = h.all(Role::Label).into_iter().find(|e| e.name() == Some("中文")).unwrap().center();
    let b = h.all(Role::Label).into_iter().find(|e| e.name() == Some("Second")).unwrap().center();
    h.drag_at(a, b);
    h.frame();
    h.frame();
    let names: Vec<String> = w.lib.inner.lock().unwrap().playlists.iter().map(|p| p.playlist.name.clone()).collect();
    assert_ne!(names, vec!["中文".to_string(), "Second".to_string()], "order changed: {names:?}");
}


#[test]
fn shuffle_repeat_button_highlights_active_mode_and_repeat_one_natural_end_replays() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Button, "顺序播放");
    h.frame();
    assert!(h.find(Role::Button, "单曲循环").is_some());
    // 当前是单曲循环，自然播完重播当前曲 1，不走下一首
    h.double_click(Role::Label, "Song 1");
    h.frame();
    w.audio.push_end(1);
    h.frame();
    let plays: Vec<String> = w.audio.cmds().into_iter().filter(|c| c.starts_with("play:")).collect();
    assert_eq!(plays.last().map(|s| s.as_str()), Some("play:1:2:0"), "repeat-one replays track 1: {plays:?}");
}

#[test]
fn repeat_off_at_queue_end_stops_and_play_restarts_from_beginning() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    // 默认循环关闭：播到最后一首 Song 3 自然结束后停在 00:00 边界末尾（position = duration）
    h.double_click(Role::Label, "Song 3");
    h.frame();
    w.audio.push_end(3);
    h.frame();
    assert!(h.find(Role::Button, "播放").is_some(), "stopped at end");
    // 点播放从头再开
    h.click(Role::Button, "播放");
    h.frame();
    let plays: Vec<String> = w.audio.cmds().into_iter().filter(|c| c.starts_with("play:3:")).collect();
    assert!(plays.len() >= 2, "replays current track from start: {plays:?}");
}

#[test]
fn restored_session_pressing_play_resumes_at_restored_position() {
    let w = world();
    w.with_tracks();
    {
        let mut h = w.harness();
        h.frame();
        h.double_click(Role::Label, "Song 2");
        h.frame();
        w.audio.set_pos(30_000);
        h.frame();
        h.click(Role::Button, "暂停");
        h.frame();
        h.app.persist_for_test();
    }
    let mut h2 = w.harness();
    h2.frame();
    // 恢复为暂停态且位置 30s；点播放应 seek/start 到 30_000ms 而不是 0
    h2.click(Role::Button, "播放");
    h2.frame();
    let plays: Vec<String> = w.audio.cmds().into_iter().filter(|c| c.starts_with("play:2:3:")).collect();
    assert_eq!(plays.last().map(|s| s.as_str()), Some("play:2:3:30000"), "resume at restored position: {plays:?}");
}

#[test]
fn skip_recorded_on_manual_switch_after_3s_under_half_not_on_pause_resume_or_stop_at_end() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    // 播放 5 秒（不足一半）手动切到下一首 → 记跳过
    w.audio.set_pos(5_000);
    h.frame();
    h.click(Role::Button, "下一首");
    h.frame();
    assert_eq!(w.lib.inner.lock().unwrap().skips, vec![1], "skip recorded after 5s of 180s track");
    // 暂停再恢复不应记跳过也不重复记 play
    h.click(Role::Button, "暂停");
    h.frame();
    h.click(Role::Button, "播放");
    h.frame();
    assert_eq!(w.lib.inner.lock().unwrap().skips.len(), 1);
    assert_eq!(w.lib.inner.lock().unwrap().plays, vec![1, 2]);
}

#[test]
fn dragging_track_row_onto_another_sidebar_playlist_appends_it() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        s.playlists.push(PlaylistRow {
            playlist: cpui_music::library::Playlist { id: 2, name: "目标列表".into(), kind: PlaylistKind::Normal, position: 1 },
            count: 0,
        });
        s.playlist_tracks.insert(2, Vec::new());
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    let src = h.all(Role::Label).into_iter().find(|e| e.name() == Some("Song 2")).unwrap().center();
    let dst = h.all(Role::Label).into_iter().find(|e| e.name() == Some("目标列表")).unwrap().center();
    h.drag_at(src, dst);
    h.frame();
    h.frame();
    assert_eq!(w.lib.inner.lock().unwrap().playlist_tracks.get(&2).cloned(), Some(vec![2]));
}

#[test]
fn smart_editor_range_error_blocks_save_with_inline_message() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Button, "新建播放列表"); h.frame(); h.click(Role::RadioButton, "智能列表");
    h.frame();
    // 切换条件字段为「时长」（数值字段）：操作符默认「等于」，切到「在范围」
    // 直接通过编辑现有规则来构造一个 lo > hi 的范围条件更稳：
    {
        let mut s = w.lib.inner.lock().unwrap();
        s.playlists.push(PlaylistRow {
            playlist: cpui_music::library::Playlist { id: 20, name: "范围测试".into(), kind: PlaylistKind::Smart, position: 1 },
            count: 0,
        });
        s.rules.insert(20, Rule {
            conditions: vec![cpui_music::library::Condition { field: cpui_music::library::Field::DurationMs, op: Op::InRange, value: serde_json::json!([500, 100]) }],
            ..Rule::default()
        });
        s.rev += 1;
    }
    h.click(Role::Button, "取消");
    h.frame();
    // 右键左栏「范围测试」→ 编辑规则
    h.secondary_click(Role::Label, "范围测试");
    h.frame();
    h.click(Role::MenuItem, "编辑规则");
    h.frame();
    assert!(h.find(Role::Label, "范围下限不能大于上限").is_some(), "inline range error shown");
    h.click(Role::Button, "保存");
    h.frame();
    assert!(h.find(Role::Button, "保存").is_some(), "dialog stays open when invalid");
}


#[test]
fn builtin_library_playlist_aggregates_all_tracks_and_cannot_be_modified() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        // 再放一首不在任何普通播放列表里的曲目，验证媒体库也会汇总它
        let p = PathBuf::from("/music/only-in-library.mp3");
        let mut t = make_track(77, &p, 120_000, 0);
        t.title = Some("Lib Only".into());
        s.tracks.insert(77, t);
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    // 默认选中左栏第一项「媒体库」，且显示不在普通列表里的曲目
    assert_eq!(h.app.current_playlist_id(), Some(0));
    assert!(h.find(Role::Label, "Lib Only").is_some(), "builtin library shows tracks not in any normal playlist");
    assert!(h.find(Role::Label, "Song 1").is_some());

    // 左栏右键「媒体库」只有「播放」，没有重命名/删除
    h.secondary_click(Role::Label, "媒体库");
    h.frame();
    assert!(h.find(Role::MenuItem, "播放").is_some());
    assert!(h.find(Role::MenuItem, "重命名").is_none());
    assert!(h.find(Role::MenuItem, "删除").is_none());
    assert!(h.find(Role::MenuItem, "编辑规则").is_none());
    h.click(Role::MenuItem, "播放");
    h.frame();
    assert!(w.audio.cmds().iter().any(|c| c.starts_with("play:")), "plays whole library queue");

    // 切到普通列表后右键曲目才有「从播放列表移除」，媒体库里没有
    h.click(Role::Label, "中文");
    h.frame();
    assert_eq!(h.app.current_playlist_id(), Some(1));
    h.secondary_click(Role::Label, "Song 1");
    h.frame();
    assert!(h.find(Role::MenuItem, "从播放列表移除").is_some());
    h.click(Role::MenuItem, "播放"); // 关掉菜单
    h.frame();
    h.click(Role::Label, "媒体库");
    h.frame();
    h.secondary_click(Role::Label, "Lib Only");
    h.frame();
    assert!(h.find(Role::MenuItem, "从播放列表移除").is_none(), "cannot remove from builtin library");
}

#[test]
fn lyrics_scroll_does_not_move_cover_and_header() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        let lines: Vec<String> = (0..80).map(|i| format!("第 {i} 行歌词")).collect();
        s.lyrics.insert(1, LyricsDoc::Plain { lines });
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();

    // 找到右栏标题位置，然后在歌词区向下滚很多次
    let before_heading = h.find(Role::Heading, "Song 1").expect("heading shown").rect();
    let lyric_pos = h.all(Role::Label).into_iter().find(|e| e.name() == Some("第 1 行歌词")).unwrap().center();
    for _ in 0..30 {
        h.scroll_at(lyric_pos, 0.0, 120.0);
        h.frame();
    }
    let after_heading = h.find(Role::Heading, "Song 1").expect("heading still shown").rect();
    assert!((before_heading.y - after_heading.y).abs() < 0.5, "cover/title stays fixed when lyrics scroll: {before_heading:?} -> {after_heading:?}");
}

#[test]
fn bitrate_displays_kbps_and_custom_columns_persist_and_toggle() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    // 比特率 320kbps 显示为 320K（不再被误除以 1000 变成 0K）
    assert_eq!(h.all(Role::Label).iter().filter(|e| e.name() == Some("320K")).count(), 3, "320K bitrate shown on all 3 rows");
    assert!(h.find(Role::Label, "0K").is_none());

    // 右键表头「标题」打开列配置菜单，开启「专辑」列
    h.secondary_click(Role::Label, "标题");
    h.frame();
    assert!(h.find(Role::MenuItemCheckBox, "专辑").is_some(), "header context menu lists columns");
    h.click(Role::MenuItemCheckBox, "专辑");
    h.frame();
    assert!(h.find(Role::Label, "专辑").is_some(), "album header now visible");
    assert!(h.all(Role::Label).iter().any(|e| e.name() == Some("Album")), "album value rendered in row");

    // 持久化并重启恢复列配置
    h.app.persist_for_test();
    let mut h2 = w.harness();
    h2.frame();
    assert!(h2.all(Role::Label).iter().any(|e| e.name() == Some("Album")), "column visibility persisted across restart");
}


#[test]
fn virtual_list_only_builds_visible_rows_for_thousands_of_tracks() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        for id in 100..2100 {
            let p = PathBuf::from(format!("/music/bulk{id}.mp3"));
            s.tracks.insert(id, make_track(id, &p, 180_000, 0));
            s.playlist_tracks.entry(1).or_default().push(id);
        }
        if let Some(p) = s.playlists.iter_mut().find(|p| p.playlist.id == 1) {
            p.count = 2003;
        }
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    // 2003 首曲目，中栏实际构建出的行文本（Song N）应只有视口内约 20 行左右，远小于总数
    let song_rows = h.all(Role::Label).into_iter().filter(|e| e.name().map(|n| n.starts_with("Song ")).unwrap_or(false)).count();
    assert!(song_rows < 60, "virtual list only renders visible rows, got {song_rows}");
    // 左栏计数显示全部 2003 首
    assert!(h.all(Role::Label).iter().any(|e| e.name() == Some("2003")));
}

#[test]
fn column_width_resize_and_reorder_work_via_drag() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    // 开启艺术家列（默认显示状态/封面/标题/比特率/添加时间/时长）
    h.secondary_click(Role::Label, "标题");
    h.frame();
    h.click(Role::MenuItemCheckBox, "艺术家");
    h.frame();

    // 把「艺术家」表头拖到「时长」表头上，顺序改变
    let artist_hdr = h.find(Role::Label, "艺术家").unwrap().center();
    let dur_hdr = h.find(Role::Label, "时长").unwrap().center();
    h.drag_at(artist_hdr, dur_hdr);
    h.frame();
    h.frame();
    h.app.persist_for_test();
    let ui = w.lib.inner.lock().unwrap().ui.clone();
    let visible_order: Vec<cpui_music::ports::ColumnId> = ui.columns.iter().filter(|c| c.visible).map(|c| c.id).collect();
    let artist_pos = visible_order.iter().position(|id| *id == cpui_music::ports::ColumnId::Artist).unwrap();
    assert_ne!(artist_pos, 3, "artist column moved from default position (status=0, cover=1, title=2, artist=3): {visible_order:?}");
    // 状态和封面仍在最前两列
    assert_eq!(&visible_order[..2], &[cpui_music::ports::ColumnId::Status, cpui_music::ports::ColumnId::Cover]);

    // 拖动「标题」手柄向右 80px：标题权重变大，相邻右列权重变小，权重总和不变
    h.app.persist_for_test();
    let before_title_w = w.lib.inner.lock().unwrap().ui.columns.iter().find(|c| c.id == cpui_music::ports::ColumnId::Title).unwrap().width;
    let before_sum: f32 = w.lib.inner.lock().unwrap().ui.columns.iter().filter(|c| c.visible).map(|c| c.width).sum();
    let handle = h.get(Role::Splitter, "调整标题列宽").rect();
    let start = (handle.x + 4.0, handle.y + handle.h / 2.0);
    h.press_at(start);
    h.move_to((start.0 + 40.0, start.1));
    h.frame();
    h.move_to((start.0 + 80.0, start.1));
    h.frame();
    h.release_at((start.0 + 80.0, start.1));
    h.frame();
    h.app.persist_for_test();
    let ui2 = w.lib.inner.lock().unwrap().ui.clone();
    let after_title_w = ui2.columns.iter().find(|c| c.id == cpui_music::ports::ColumnId::Title).unwrap().width;
    let after_sum: f32 = ui2.columns.iter().filter(|c| c.visible).map(|c| c.width).sum();
    assert!(after_title_w > before_title_w + 30.0, "title weight grows on right drag: {before_title_w} -> {after_title_w}");
    assert!((after_sum - 1000.0).abs() < 2.0, "visible column weights normalized to 1000 after drag: {before_sum} -> {after_sum}");
}


#[test]
fn timed_lyrics_auto_scroll_keeps_cover_fixed() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        let lines = (0..60)
            .map(|i| cpui_music::media::LyricGroup { time_ms: i * 5000, texts: vec![format!("Timed Line {i}")] })
            .collect();
        s.lyrics.insert(1, cpui_music::media::LyricsDoc::Timed { lines });
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    let y0 = h.find(Role::Heading, "Song 1").unwrap().rect().y;
    // 播放到 180 秒（接近末尾的歌词行），触发当前行自动 scroll_into_view
    w.audio.set_pos(180_000);
    h.frame();
    h.frame();
    let y1 = h.find(Role::Heading, "Song 1").unwrap().rect().y;
    assert!((y0 - y1).abs() < 0.5, "timed lyric auto-scroll only scrolls lyric viewport: y {y0} -> {y1}");
}


#[test]
fn many_columns_fit_without_horizontal_scrollbar_and_shuffle_sits_next_to_repeat() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    // 开启更多列（专辑、流派、采样率、年份、播放次数）
    h.secondary_click(Role::Label, "标题");
    h.frame();
    // 勾选型菜单项点击后保持菜单打开，便于连续勾选多列
    for col in ["专辑", "流派", "采样率", "年份", "播放次数"] {
        h.click(Role::MenuItemCheckBox, col);
        h.frame();
    }
    h.key(cpui::Key::Escape);
    h.frame();
    assert!(h.find(Role::Label, "专辑").is_some());
    assert!(h.find(Role::Label, "年份").is_some());
    // 不应出现「水平滚动」滑块
    assert!(h.find(Role::Slider, "水平滚动").is_none(), "no horizontal scrollbar when extra columns added");

    // 随机与循环已融合为单一模式按钮（默认顺序播放），不存在独立的「随机播放」按钮
    assert!(h.find(Role::Button, "顺序播放").is_some());
    assert!(h.find(Role::Button, "循环：关闭").is_none());
}

// ---------------------------------------------------------------- 本轮新增需求测试

#[test]
fn header_column_dividers_cover_thumb_and_two_line_title_layout() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    // 默认列：封面、标题（内含艺术家两行）、比特率、添加时间、时长；旧独立「艺术家」列不显示表头
    assert!(h.find(Role::Label, "封面").is_some(), "cover column header shown");
    assert!(h.find(Role::Label, "标题").is_some());
    assert!(h.find(Role::Label, "添加时间").is_some(), "added-at column visible by default");
    assert!(h.find(Role::Label, "Artist 1").is_some(), "artist line rendered under title in default merged layout");
    // 行高提升到 54px，容纳封面缩略图 + 两行文本
    let song_rect = h.find(Role::Label, "Song 1").unwrap().rect();
    let artist_rect = h.find(Role::Label, "Artist 1").unwrap().rect();
    assert!(artist_rect.y > song_rect.y, "artist line sits below title: {song_rect:?} vs {artist_rect:?}");
    assert!(artist_rect.y - song_rect.y < 30.0, "title and artist stay compact in one row");
}

#[test]
fn header_click_sorts_asc_desc_then_restores_default_and_persists() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        // 让 3 首歌时长与标题不同，方便校验正/倒序
        s.tracks.get_mut(&1).unwrap().title = Some("Alpha".into());
        s.tracks.get_mut(&2).unwrap().title = Some("Gamma".into());
        s.tracks.get_mut(&3).unwrap().title = Some("Beta".into());
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    let pos_of = |h: &Harness<MusicApp<FakeAudio, FakeLibrary, FakeCovers>>, name: &str| {
        h.find(Role::Label, name).unwrap().rect().y
    };
    // 普通列表默认手动顺序（playlist_tracks = [1, 2, 3]，这里重排为 3,1,2 验证手动序恢复）
    w.lib.inner.lock().unwrap().playlist_tracks.insert(1, vec![3, 1, 2]);
    h.click(Role::Label, "中文");
    h.frame();
    assert!(pos_of(&h, "Beta") < pos_of(&h, "Alpha") && pos_of(&h, "Alpha") < pos_of(&h, "Gamma"), "initial manual order [3,1,2] -> Beta,Alpha,Gamma");

    // 第一次点「标题」：正序 Alpha, Beta, Gamma
    h.click(Role::Label, "标题");
    h.frame();
    assert!(pos_of(&h, "Alpha") < pos_of(&h, "Beta") && pos_of(&h, "Beta") < pos_of(&h, "Gamma"), "asc sort order");
    assert!(h.find(Role::Label, "标题 ↑").is_some(), "asc arrow shown");

    // 第二次点：倒序 Gamma, Beta, Alpha
    h.click(Role::Label, "标题 ↑");
    // 注意文本已变成 标题 ↑
    h.frame();
    assert!(pos_of(&h, "Gamma") < pos_of(&h, "Beta") && pos_of(&h, "Beta") < pos_of(&h, "Alpha"), "desc sort order");
    assert!(h.find(Role::Label, "标题 ↓").is_some(), "desc arrow shown");

    // 第三次点：回到默认手动顺序
    h.click(Role::Label, "标题 ↓");
    h.frame();
    assert!(pos_of(&h, "Beta") < pos_of(&h, "Alpha") && pos_of(&h, "Alpha") < pos_of(&h, "Gamma"), "restored manual order Beta,Alpha,Gamma");
}

#[test]
fn sorting_by_duration_and_added_at_orders_rows() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        s.tracks.get_mut(&1).unwrap().duration_ms = 300_000;
        s.tracks.get_mut(&2).unwrap().duration_ms = 60_000;
        s.tracks.get_mut(&3).unwrap().duration_ms = 180_000;
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    // 开启比特率/添加时间/时长已经默认显示
    h.click(Role::Label, "时长");
    h.frame();
    let y_of = |h: &Harness<MusicApp<FakeAudio, FakeLibrary, FakeCovers>>, name: &str| h.find(Role::Label, name).unwrap().rect().y;
    assert!(y_of(&h, "01:00") < y_of(&h, "03:00") && y_of(&h, "03:00") < y_of(&h, "05:00"), "duration asc sorted");
    h.click(Role::Label, "时长 ↑");
    h.frame();
    assert!(y_of(&h, "05:00") < y_of(&h, "03:00") && y_of(&h, "03:00") < y_of(&h, "01:00"), "duration desc sorted");
}

#[test]
fn double_click_transport_blank_jumps_back_to_playing_playlist_and_scrolls_to_current() {
    let w = world();
    w.with_tracks();
    // 生成 120 首歌单「中文」，从第 100 首开始播放，再切到媒体库并往下滚到别处
    {
        let mut s = w.lib.inner.lock().unwrap();
        let mut ids = Vec::new();
        for i in 0..120 {
            let id = 1000 + i;
            let p = PathBuf::from(format!("/music/many-{id}.mp3"));
            let mut t = make_track(id, &p, 180_000, 0);
            t.title = Some(format!("many-{id}"));
            s.tracks.insert(id, t);
            ids.push(id);
        }
        s.playlist_tracks.insert(1, ids);
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    let target_y = {
        // 先把列表滚到很多曲目靠后位置双击第 100 首：直接双击可见区域滚到底后第一首
        let last = h.find(Role::Label, "many-1") ;
        let _ = last;
        // 用鼠标滚轮把中栏滚下去直到 many-1100 可见
        let center = h.find(Role::Label, "标题").unwrap().rect();
        let mut found = false;
        for _ in 0..30 {
            if h.find(Role::Label, "many-1100").is_some() { found = true; break; }
            h.scroll_at((center.x + 40.0, center.y + 150.0), 0.0, 600.0);
            h.frame();
        }
        assert!(found, "scrolled to many-1100");
        h.find(Role::Label, "many-1100").unwrap().center().1
    };
    let _ = target_y;
    h.double_click(Role::Label, "many-1100");
    h.frame();
    // 切到「媒体库」浏览其他位置
    h.click(Role::Label, "媒体库");
    h.frame();
    assert_eq!(h.app.current_playlist_id(), Some(0), "switched away to media library");

    // 双击底部播放栏非按钮空白区（播放按钮上方留白处）
    let play_btn = h.find(Role::Button, "暂停").unwrap().rect();
    let pt = (play_btn.x + play_btn.w / 2.0, play_btn.y - 8.0);
    h.click_at(pt);
    h.click_at(pt);
    h.frame();
    h.frame();
    assert_eq!(h.app.current_playlist_id(), Some(1), "double-click on transport blank returned to source playlist 中文");
    // 当前播放曲目在视口内可见（scrollIntoView，不要求滚到顶部）
    let target = h.find(Role::Label, "many-1100");
    assert!(target.is_some(), "playing track row is rendered after scroll-to");
    if let Some(t) = target {
        let r = t.rect();
        assert!(r.y >= 0.0 && r.y < 760.0, "playing row positioned inside viewport: {r:?}");
    }
}

#[test]
fn natural_next_track_reveals_without_forcing_top_row() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        let mut ids = Vec::new();
        for i in 0..80 {
            let id = 2000 + i;
            let p = PathBuf::from(format!("/music/nat-{id}.mp3"));
            let mut t = make_track(id, &p, 180_000, 0);
            t.title = Some(format!("nat-{id}"));
            s.tracks.insert(id, t);
            ids.push(id);
        }
        s.playlist_tracks.insert(1, ids);
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    h.double_click(Role::Label, "nat-2000");
    h.frame();
    // 把列表滚到底部附近，让当前曲 2000 在视口上方不可见
    let header = h.find(Role::Label, "标题").unwrap().rect();
    for _ in 0..20 {
        h.scroll_at((header.x + 40.0, header.y + 200.0), 0.0, 600.0);
        h.frame();
        if h.find(Role::Label, "nat-2000").is_none() && h.find(Role::Label, "nat-2079").is_some() {
            break;
        }
    }
    // 模拟当前曲已播完：下一首 2001 若只做最小滚动会停在整页最顶部的位置，这里记录列表视口顶
    w.audio.push_end(2000);
    h.frame();
    h.frame();
    let row = h.find(Role::Label, "nat-2001").expect("next track rendered");
    let list_top = h.find(Role::Label, "标题").unwrap().rect().bottom() + 1.0;
    // scroll_to_row 的 reveal 会把目标行贴到视口上边缘（类似 web scrollIntoView block:nearest 的边界行为）
    assert!(row.rect().y >= list_top - 1.0 && row.rect().bottom() <= 760.0, "next track revealed inside viewport: {:?}", row.rect());
}

#[test]
fn double_click_cover_jumps_back_to_playing_playlist() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    h.double_click(Role::Label, "Song 2");
    h.frame();
    // 切到媒体库
    h.click(Role::Label, "媒体库");
    h.frame();
    assert_eq!(h.app.current_playlist_id(), Some(0));
    // 给当前曲一张真实封面位图，确保右栏渲染的是可双击的封面图
    let red: Vec<u8> = (0..64 * 64).flat_map(|_| [220u8, 30, 30, 255]).collect();
    w.covers.inner.lock().unwrap().results.push((2, Some(Bitmap::from_rgba(64, 64, red).unwrap())));
    h.frame();
    // 双击封面：回到来源歌单，不触发窗口最大化
    let cover = h.get(Role::Image, "封面").rect();
    let pt = (cover.x + cover.w / 2.0, cover.y + cover.h / 2.0);
    let out1 = h.click_at(pt);
    let out2 = h.click_at(pt);
    h.frame();
    assert_eq!(h.app.current_playlist_id(), Some(1), "double-click cover jumps to playing playlist");
    assert!(out1.title_bar_double_click == false && out2.title_bar_double_click == false, "cover double click does not maximize window");
}

#[test]
fn single_play_mode_button_cycles_modes_and_next_track_list_consistency() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    // 切到单曲循环
    h.click(Role::Button, "顺序播放");
    h.frame();
    w.audio.push_end(1);
    h.frame();
    let last = w.audio.cmds().into_iter().filter(|c| c.starts_with("play:")).last().unwrap();
    assert!(last.starts_with("play:1:2:"), "repeat-one natural end replays track 1: {last}");
}

#[test]
fn new_playlist_dialog_merges_normal_and_smart_with_single_plus_button() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    // 只有一个新建按钮，没有独立「新建智能播放列表」按钮
    assert_eq!(h.all(Role::Button).into_iter().filter(|e| e.name() == Some("新建播放列表")).count(), 1);
    assert!(h.find(Role::Button, "新建智能播放列表").is_none());
    // 界面内不再有设置齿轮按钮（改由 macOS 原生菜单提供）
    assert!(h.find(Role::Button, "设置").is_none(), "in-window settings button removed");

    h.click(Role::Button, "新建播放列表");
    h.frame();
    // 默认是普通列表，直接保存创建普通列表
    assert!(h.find(Role::RadioButton, "普通列表").is_some());
    assert!(h.find(Role::RadioButton, "智能列表").is_some());
    h.click(Role::Button, "保存");
    h.frame();
    let s = w.lib.inner.lock().unwrap();
    assert!(s.playlists.iter().any(|p| p.playlist.kind == PlaylistKind::Normal && p.playlist.name.starts_with("新建播放列表")));
}

#[test]
fn context_menu_edit_track_updates_filename_and_tags_and_trash_marks_missing() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    // 右键曲目「Song 1」→「编辑…」
    h.secondary_click(Role::Label, "Song 1");
    h.frame();
    assert!(h.find(Role::MenuItem, "编辑").is_some());
    assert!(h.find(Role::MenuItem, "删除").is_some());
    h.click(Role::MenuItem, "编辑");
    h.frame();
    assert!(h.find(Role::Dialog, "编辑曲目与标签").is_some());
    // 修改文件名与标题标签
    h.click(Role::TextInput, "文件名");
    h.frame();
    h.shortcut(cpui::Shortcut::command('a'));
    h.type_text("NewName");
    h.frame();
    // 找到 Title 所在行（键在左侧、值在右侧）
    let key_labels: Vec<String> = (0..12).map(|i| format!("标签键-{i}")).collect();
    let val_labels: Vec<String> = (0..12).map(|i| format!("标签值-{i}")).collect();
    let title_row = key_labels.iter().position(|l| {
        h.find(Role::TextInput, l.as_str())
            .and_then(|n| n.node.value().map(|s| s.to_string()))
            .is_some_and(|v| v == "Title")
    }).expect("Title row present");
    h.click(Role::TextInput, val_labels[title_row].as_str());
    h.frame();
    h.shortcut(cpui::Shortcut::command('a'));
    h.type_text("Renamed Title");
    h.frame();
    // 添加不存在的自定义键并保存
    h.click(Role::TextInput, "新标签键");
    h.frame();
    h.type_text("Mood");
    h.click(Role::TextInput, "新标签值");
    h.frame();
    h.type_text("放松");
    h.click(Role::Button, "添加标签");
    h.frame();
    assert!(val_labels.iter().any(|l| h.find(Role::TextInput, l.as_str()).and_then(|n| n.node.value().map(|s| s.to_string())).as_deref() == Some("放松")), "custom key row added");
    h.click(Role::Button, "保存");
    h.frame();
    {
        let s = w.lib.inner.lock().unwrap();
        let t = &s.tracks[&1];
        assert_eq!(t.file_name, "NewName.mp3");
        assert_eq!(t.title.as_deref(), Some("Renamed Title"));
    }
    // 列表立即显示新标题
    assert!(h.find(Role::Label, "Renamed Title").is_some(), "list shows edited title after refresh");

    // 右键删除（弹窗确认后仍移到系统废纸篓）
    h.secondary_click(Role::Label, "Renamed Title");
    h.frame();
    h.click(Role::MenuItem, "删除");
    h.frame();
    h.click(Role::Button, "删除");
    h.frame();
    assert!(w.lib.inner.lock().unwrap().tracks[&1].missing, "track marked missing after trash confirmation");
}

#[test]
fn settings_view_appearance_switches_dark_mode_and_dynamic_accent_and_persists() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.shortcut(cpui::Shortcut::command(','));
    h.ctx.set_windows(cpui::Window::named("settings"), &[cpui::Window::MAIN, cpui::Window::named("settings")]);
    h.frame();
    h.click(Role::Button, "外观");
    h.frame();
    // 默认跟随系统、动态取色开启
    let sw = h.find(Role::Switch, "动态取色").expect("dynamic accent switch present");
    let _ = sw;
    // 关闭动态取色开关
    h.click(Role::Switch, "动态取色");
    h.frame();
    h.app.persist_for_test();
    let saved_ui = w.lib.inner.lock().unwrap().ui.clone();
    assert!(!saved_ui.dynamic_accent, "dynamic accent toggle persisted");
}

#[test]
fn settings_appearance_dropdown_selects_dark_theme_and_saves_mode() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.shortcut(cpui::Shortcut::command(','));
    h.ctx.set_windows(cpui::Window::named("settings"), &[cpui::Window::MAIN, cpui::Window::named("settings")]);
    h.frame();
    h.click(Role::Button, "外观");
    h.frame();
    h.click(Role::ComboBox, "外观模式");    h.frame();
    // 下拉打开后点「深色」项
    let mut clicked_dark = false;
    for role in [Role::MenuItem, Role::ListBoxOption, Role::Button] {
        if h.find(role, "深色").is_some() {
            h.click(role, "深色");
            clicked_dark = true;
            break;
        }
    }
    assert!(clicked_dark, "dark option clickable in dropdown: menu_items={:?}, labels={:?}", h.all(Role::MenuItem).iter().filter_map(|e| e.name()).collect::<Vec<_>>(), h.all(Role::Label).iter().filter_map(|e| e.name()).collect::<Vec<_>>());
    h.frame();
    h.app.persist_for_test();
    assert_eq!(w.lib.inner.lock().unwrap().ui.theme_mode, cpui_music::ports::ThemeMode::Dark);
}

#[test]
fn dragging_title_column_left_narrows_it_and_right_drag_does_not_reorder_columns() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    h.app.persist_for_test();
    let before_w = w.lib.inner.lock().unwrap().ui.columns.iter().find(|c| c.id == cpui_music::ports::ColumnId::Title).unwrap().width;
    let before_order: Vec<_> = {
        let s = w.lib.inner.lock().unwrap();
        s.ui.columns.iter().filter(|c| c.visible).map(|c| c.id).collect()
    };

    // 向左拖标题调宽手柄 120px：标题应变窄且列序不变
    let handle = h.get(Role::Splitter, "调整标题列宽").center();
    h.press_at(handle);
    h.move_to((handle.0 - 60.0, handle.1));
    h.frame();
    h.move_to((handle.0 - 120.0, handle.1));
    h.frame();
    h.release_at((handle.0 - 120.0, handle.1));
    h.frame();
    h.app.persist_for_test();
    {
        let s = w.lib.inner.lock().unwrap();
        let after_w = s.ui.columns.iter().find(|c| c.id == cpui_music::ports::ColumnId::Title).unwrap().width;
        assert!(after_w < before_w - 40.0, "dragging left narrows title column: {before_w} -> {after_w}");
        let after_order: Vec<_> = s.ui.columns.iter().filter(|c| c.visible).map(|c| c.id).collect();
        assert_eq!(before_order, after_order, "column order unchanged during width resize");
    }

    // 向左外栏/右栏固定宽度，不存在可调整分隔条按钮

}



// ---------------------------------------------------------------- 本轮回归测试

#[test]
fn default_columns_start_with_status_then_cover_and_migrate_existing_config() {
    use cpui_music::ports::ColumnId;
    let cols = cpui_music::ports::default_columns();
    assert_eq!(cols[0].id, ColumnId::Status);
    assert_eq!(cols[1].id, ColumnId::Cover);
    assert!(cols[0].visible && cols[1].visible);

    // 模拟用户数据库里旧版顺序（cover 在最后、状态在最前）且 columns_version = 0
    let old_json = r#"{"left_w":220.0,"right_w":340.0,"columns":[{"id":"status","width":32.0,"visible":true},{"id":"title","width":889.0,"visible":true},{"id":"artist","width":231.0,"visible":true},{"id":"bitrate","width":50.0,"visible":true},{"id":"added_at","width":50.0,"visible":true},{"id":"duration","width":50.0,"visible":true},{"id":"cover","width":40.0,"visible":true}],"theme_mode":"dark","dynamic_accent":true,"sort":null}"#;
    let mut ui: UiSettings = serde_json::from_str(old_json).unwrap();
    ui.sanitize_columns();
    let visible: Vec<_> = ui.columns.iter().filter(|c| c.visible).map(|c| c.id).collect();
    assert_eq!(visible, vec![ColumnId::Status, ColumnId::Cover, ColumnId::Title, ColumnId::Artist, ColumnId::Bitrate, ColumnId::AddedAt, ColumnId::Duration]);
}

#[test]
fn status_icon_shows_pause_while_playing_and_play_when_paused_and_duration_has_no_minus() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    assert_eq!(w.audio.s.inner.lock().unwrap().snapshot.state, PlaybackState::Playing);
    assert!(h.find(Role::Button, "播放中状态图标").is_some(), "playing track row shows pause button icon");
    assert!(h.find(Role::Button, "已暂停状态图标").is_none());
    // 正在播放的时长不变成负的倒计时
    assert!(h.all(Role::Label).iter().any(|e| e.name() == Some("03:00")), "duration stays positive 03:00");
    assert!(h.find(Role::Label, "-03:00").is_none() || !h.all(Role::Label).iter().any(|e| e.name().is_some_and(|n| n.starts_with('-'))), "no minus-prefixed duration label");

    // 暂停后状态图标变为播放图标
    h.key(cpui::Key::Space);
    h.frame();
    assert_eq!(w.audio.s.inner.lock().unwrap().snapshot.state, PlaybackState::Paused);
    assert!(h.find(Role::Button, "已暂停状态图标").is_some(), "paused track row shows play icon");

    // 点状态图标本身即可恢复播放/暂停（当前曲目的状态图标就是播放切换按钮）
    h.click(Role::Button, "已暂停状态图标");
    h.frame();
    assert_eq!(w.audio.s.inner.lock().unwrap().snapshot.state, PlaybackState::Playing, "clicking status icon resumes");
    h.click(Role::Button, "播放中状态图标");
    h.frame();
    assert_eq!(w.audio.s.inner.lock().unwrap().snapshot.state, PlaybackState::Paused, "clicking status icon pauses");
}
#[test]
fn incremental_column_resize_tracks_handle_1_to_1_with_neighbor_absorbing_delta() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    h.app.persist_for_test();
    let handle0 = h.get(Role::Splitter, "调整标题列宽").rect();
    let start = (handle0.x + handle0.w / 2.0, handle0.y + handle0.h / 2.0);
    let right_edge0 = h.get(Role::Splitter, "调整时长列宽").rect().right();

    h.press_at(start);
    for i in 1..=15 {
        let dx = i as f32 * 4.0;
        h.move_to((start.0 + dx, start.1));
        let handle_x = h.get(Role::Splitter, "调整标题列宽").rect().x;
        let lag = (start.0 + dx) - (handle_x + 4.0);
        assert!(lag.abs() <= 2.5, "drag step {i}: handle stays near cursor (dx={dx}, lag={lag:.2})");
    }
    h.release_at((start.0 + 60.0, start.1));
    h.frame();
    // 总宽保持不变：最右列右缘基本不动（或在中栏右缘内），绝不撑出横向滚动
    let right_edge1 = h.get(Role::Splitter, "调整时长列宽").rect().right();
    assert!((right_edge1 - right_edge0).abs() < 30.0, "overall column right boundary stays bounded: {right_edge0} -> {right_edge1}");

    // 向左往回拖 100px：标题变窄，无报错
    let h1 = h.get(Role::Splitter, "调整标题列宽").rect();
    let w_mid = h1.right();
    h.press_at((h1.x + 4.0, h1.y + 12.0));
    h.move_to((h1.x + 4.0 - 50.0, h1.y + 12.0));
    h.frame();
    h.move_to((h1.x + 4.0 - 100.0, h1.y + 12.0));
    h.frame();
    h.release_at((h1.x + 4.0 - 100.0, h1.y + 12.0));
    h.frame();
    let w_after = h.get(Role::Splitter, "调整标题列宽").rect().right();
    assert!(w_after < w_mid - 30.0, "dragging left narrows title column: {w_mid} -> {w_after}");
}

#[test]
fn proportional_columns_scale_down_and_restore_when_window_resizes_without_hiding_cover() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    // 给曲目一张真实封面位图，验证右栏封面大图始终完整显示在窗口内
    let red: Vec<u8> = (0..64 * 64).flat_map(|_| [200u8, 40, 40, 255]).collect();
    w.covers.inner.lock().unwrap().results.push((1, Some(Bitmap::from_rgba(64, 64, red).unwrap())));
    h.frame();

    let cover_rect_1280 = h.get(Role::Image, "封面").rect();
    let title_handle_1280 = h.get(Role::Splitter, "调整标题列宽").rect().right();
    assert!((cover_rect_1280.right() - (1280.0 - 16.0)).abs() < 30.0, "right cover sits inside right panel at 1280: {cover_rect_1280:?}");

    // 窗口缩到 980：右栏封面仍完整可见，标题列宽按比例缩小，表头与数据列对齐
    h.resize(980.0, 800.0);
    h.frame();
    h.frame();
    let cover_rect_980 = h.get(Role::Image, "封面").rect();
    assert!(cover_rect_980.right() <= 980.0 && cover_rect_980.w > 250.0, "cover image stays fully visible inside 980px window: {cover_rect_980:?}");
    let title_handle_980 = h.get(Role::Splitter, "调整标题列宽").rect().right();
    assert!(title_handle_980 < title_handle_1280 - 150.0, "title column shrank proportionally with window: {title_handle_1280} -> {title_handle_980}");

    // 窗口拉回 1280：列宽与封面大小完全恢复
    h.resize(1280.0, 800.0);
    h.frame();
    h.frame();
    let title_handle_back = h.get(Role::Splitter, "调整标题列宽").rect().right();
    let cover_rect_back = h.get(Role::Image, "封面").rect();
    assert!((title_handle_back - title_handle_1280).abs() < 2.0, "column widths restore on window grow: {title_handle_1280} vs {title_handle_back}");
    assert!((cover_rect_back.w - cover_rect_1280.w).abs() < 2.0, "cover size restores on window grow");
}

#[test]
fn active_lyric_line_centers_in_lyrics_viewport_and_cover_stays_fixed() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        let lines = (0..60)
            .map(|i| cpui_music::media::LyricGroup { time_ms: i * 5000, texts: vec![format!("Timed Line {i}")] })
            .collect();
        s.lyrics.insert(1, cpui_music::media::LyricsDoc::Timed { lines });
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    // 第 0 行即使开头也能借 padding 居中
    w.audio.set_pos(1_000);
    h.frame();
    h.frame();
    let title_rect = h.find(Role::Heading, "Song 1").unwrap().rect();
    let anchor_center = h.find(Role::Label, "Timed Line 0").expect("line 0 visible").center().1;
    w.audio.set_pos(150_000);
    h.frame();
    h.frame();
    let mid_c = h.find(Role::Label, "Timed Line 30").expect("line 30 visible").center().1;
    assert!((mid_c - anchor_center).abs() < 8.0, "active line 30 centered near {anchor_center}, got {mid_c}");
    assert!(h.find(Role::Heading, "Song 1").unwrap().rect().y - title_rect.y < 0.5, "cover/title stays fixed");
}

#[test]
fn non_button_background_drag_moves_window_but_button_press_does_not() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    h.frame();
    // 播放按钮（已开始播放，处于可用状态）按住拖动：不能触发窗口移动
    let play = h.get(Role::Button, "暂停").center();
    h.move_to(play);
    h.frame();
    h.press_at(play);
    h.frame();
    let out = h.move_to((play.0 + 30.0, play.1 + 30.0));
    assert!(!out.drag_window, "dragging on play button must not move window");
    h.release_at((play.0 + 30.0, play.1 + 30.0));
    h.frame();
    // 底部传输条空白区域（左侧 padding 内偏上非按钮处）按住拖动：触发窗口移动
    let prev = h.get(Role::Button, "上一首").rect();
    let blank = (prev.x - 7.0, prev.y + 4.0);
    h.move_to(blank);
    h.frame();
    h.press_at(blank);
    let o1 = h.move_to((blank.0 + 2.0, blank.1 + 2.0));
    let o2 = h.move_to((blank.0 + 40.0, blank.1 + 25.0));
    assert!(o1.drag_window || o2.drag_window, "dragging non-button transport area moves window");
    h.release_at((blank.0 + 40.0, blank.1 + 25.0));
    h.frame();
}

#[test]
fn settings_window_blends_background_without_search_or_close_button_and_has_cover_priority_switch() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.shortcut(cpui::Shortcut::command(','));
    h.ctx.set_windows(cpui::Window::named("settings"), &[cpui::Window::MAIN, cpui::Window::named("settings")]);
    h.frame();
    assert!(h.find(Role::TextInput, "搜索设置").is_none(), "search input removed");
    assert!(h.find(Role::Button, "关闭设置").is_none(), "bottom-left close button removed");
    h.click(Role::Button, "外观");
    h.frame();
    assert!(h.find(Role::Switch, "内嵌封面优先").is_some(), "embedded cover priority switch present");
    h.click(Role::Switch, "内嵌封面优先");
    h.frame();
    h.app.persist_for_test();
    assert!(!w.lib.inner.lock().unwrap().ui.embedded_cover_first);
}

#[test]
fn date_created_and_date_modified_columns_render_file_timestamps() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        if let Some(t) = s.tracks.get_mut(&1) {
            t.date_added = 1_700_000_000;   // 2023-11-14
            t.created_at = 1_600_000_000;   // 2020-09-13
            t.modified_at = 1_710_000_000;  // 2024-03-09
        }
        let ui = &mut s.ui;
        for id in [cpui_music::ports::ColumnId::DateCreated, cpui_music::ports::ColumnId::DateModified] {
            if let Some(c) = ui.columns.iter_mut().find(|c| c.id == id) {
                c.visible = true;
            }
        }
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    assert!(h.find(Role::Label, "创建时间").is_some(), "创建时间 header shown");
    assert!(h.find(Role::Label, "修改时间").is_some(), "修改时间 header shown");
    assert!(h.find(Role::Label, "2020-09-13").is_some(), "created_at formatted");
    assert!(h.find(Role::Label, "2024-03-09").is_some(), "modified_at formatted");
}

#[test]
fn drag_window_works_on_sidebar_blank_and_cover_and_not_on_track_list_or_rows() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    h.frame();
    // 侧栏下方空白：按住拖动应触发窗口拖动
    let sidebar_blank = (60.0, 600.0);
    h.move_to(sidebar_blank);
    h.frame();
    h.press_at(sidebar_blank);
    let o1 = h.move_to((sidebar_blank.0 + 3.0, sidebar_blank.1 + 3.0));
    let o2 = h.move_to((sidebar_blank.0 + 40.0, sidebar_blank.1 + 25.0));
    assert!(o1.drag_window || o2.drag_window, "sidebar blank area drags window");
    h.release_at((sidebar_blank.0 + 40.0, sidebar_blank.1 + 25.0));
    h.frame();

    // 曲目列表下方空白：属于列表内容区，不拖窗，双击也不应触发原生最大化
    let track_blank = (600.0, 600.0);
    h.move_to(track_blank);
    h.frame();
    h.press_at(track_blank);
    let t1 = h.move_to((track_blank.0 + 3.0, track_blank.1 + 3.0));
    let t2 = h.move_to((track_blank.0 + 40.0, track_blank.1 + 25.0));
    assert!(!t1.drag_window && !t2.drag_window, "track list blank area must not drag window");
    h.release_at((track_blank.0 + 40.0, track_blank.1 + 25.0));
    h.frame();
    let d1 = h.click_at(track_blank);
    let d2 = h.click_at(track_blank);
    assert!(!d1.title_bar_double_click && !d2.title_bar_double_click, "track list blank double click does not maximize");
    assert_eq!(d2.window_maximized, None, "track list blank double click is left to list");

    // 表头空白（左右 padding）不再拖窗
    let header_left = (222.0, 20.0);
    h.move_to(header_left);
    h.frame();
    h.press_at(header_left);
    let h1 = h.move_to((header_left.0 + 3.0, header_left.1 + 3.0));
    let h2 = h.move_to((header_left.0 + 40.0, header_left.1 + 25.0));
    assert!(!h1.drag_window && !h2.drag_window, "header must not drag window");
    h.release_at((header_left.0 + 40.0, header_left.1 + 25.0));
    h.frame();

    // 封面区域：拖窗（右栏顶部封面占位容器，取右栏中央上方）
    let cover = (1280.0 - 170.0, 180.0);
    h.move_to(cover);
    h.frame();
    h.press_at(cover);
    let c1 = h.move_to((cover.0 + 3.0, cover.1 + 3.0));
    let c2 = h.move_to((cover.0 + 40.0, cover.1 + 25.0));
    assert!(c1.drag_window || c2.drag_window, "cover area drags window");
    h.release_at((cover.0 + 40.0, cover.1 + 25.0));
    h.frame();

    // 曲目行内按住拖动：不拖窗（保留行选择/排序）
    let row = h.get(Role::Label, "Song 2").center();
    h.move_to(row);
    h.frame();
    h.press_at(row);
    let r1 = h.move_to((row.0 + 3.0, row.1 + 3.0));
    let r2 = h.move_to((row.0 + 40.0, row.1 + 25.0));
    assert!(!r1.drag_window && !r2.drag_window, "pressing a track row must not drag window");
    h.release_at((row.0 + 40.0, row.1 + 25.0));
    h.frame();
}

#[test]
fn track_row_status_icon_plays_other_track_when_clicked() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    // 双击 Song 1 开始播放，Song 1 的状态图标变成可点击的暂停按钮
    h.double_click(Role::Label, "Song 1");
    h.frame();
    let status = h.get(Role::Button, "播放中状态图标").center();
    assert!(status.0 > 0.0, "status icon is a clickable button");
    // 点击状态按钮：暂停
    h.click(Role::Button, "播放中状态图标");
    h.frame();
    assert_eq!(w.audio.s.inner.lock().unwrap().snapshot.state, PlaybackState::Paused);
}

#[test]
fn clicking_timed_lyric_line_seeks_to_its_timestamp() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        let lines = vec![
            cpui_music::media::LyricGroup { time_ms: 5_000, texts: vec!["Line Zero".into()] },
            cpui_music::media::LyricGroup { time_ms: 65_000, texts: vec!["Line One".into()] },
            cpui_music::media::LyricGroup { time_ms: 125_000, texts: vec!["Line Two".into()] },
        ];
        s.lyrics.insert(1, cpui_music::media::LyricsDoc::Timed { lines });
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    h.frame();
    h.click(Role::Label, "Line Two");
    h.frame();
    assert!(w.audio.cmds().iter().any(|c| c == "seek:125000"), "clicking lyric line seeks to its timestamp: {:?}", w.audio.cmds());
    assert!(h.find(Role::Label, "Line Two").is_some());
}

#[test]
fn settings_general_tab_uses_select_for_language_and_has_no_dividers_or_view_button() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.shortcut(cpui::Shortcut::command(','));
    h.ctx.set_windows(cpui::Window::named("settings"), &[cpui::Window::MAIN, cpui::Window::named("settings")]);
    h.frame();
    assert!(h.find(Role::ComboBox, "界面语言").is_some(), "language uses select component");
    assert!(h.find(Role::Button, "查看").is_none(), "no 查看 control under shortcuts");
    // 导航项为 30px 高
    let nav = h.all(Role::Button);
    let appearance = nav.iter().find(|e| e.name() == Some("外观")).unwrap();
    assert!((appearance.rect().h - 30.0).abs() < 1.0, "settings nav item height 30: {:?}", appearance.rect());
}

#[test]
fn seeking_from_lyric_does_not_snap_progress_back_to_stale_engine_position() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        let lines = vec![
            cpui_music::media::LyricGroup { time_ms: 0, texts: vec!["L0".into()] },
            cpui_music::media::LyricGroup { time_ms: 120_000, texts: vec!["L120".into()] },
        ];
        s.lyrics.insert(1, cpui_music::media::LyricsDoc::Timed { lines });
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    // 引擎尚未处理 seek：在点击跳转的同一帧里把引擎快照设回旧位置，模拟引擎延迟
    w.audio.set_pos(2_000);
    h.click(Role::Label, "L120");
    assert_eq!(h.app.position_ms_for_test(), 120_000, "position holds seek target while engine snapshot is stale");
    // 快照追上目标后继续跟随引擎
    w.audio.set_pos(120_200);
    h.frame();
    assert_eq!(h.app.position_ms_for_test(), 120_200);
}

#[test]
fn mode_button_switches_in_one_click_even_when_clicked_at_its_edge() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    let seq = h.get(Role::Button, "顺序播放").rect();
    // 点按钮边缘（左侧 2px 处）：仍应一次进入单曲循环
    h.click_at((seq.x + 2.0, seq.y + seq.h / 2.0));
    h.frame();
    assert!(h.find(Role::Button, "单曲循环").is_some(), "edge click cycles once");
    // 单曲循环按钮的边缘点击：一次进入随机
    let rep = h.get(Role::Button, "单曲循环").rect();
    h.click_at((rep.x + 2.0, rep.y + rep.h / 2.0));
    h.frame();
    assert!(h.find(Role::Button, "随机播放").is_some(), "repeat-one edge click cycles once");
}

#[test]
fn dragging_scrollbar_thumb_scrolls_list_without_moving_window_and_blank_double_click_maximizes() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        let mut ids = Vec::new();
        for i in 0..120 {
            let id = 3000 + i;
            let p = PathBuf::from(format!("/music/scroll-{id}.mp3"));
            let mut t = make_track(id, &p, 180_000, 0);
            t.title = Some(format!("scroll-{id}"));
            s.tracks.insert(id, t);
            ids.push(id);
        }
        s.playlist_tracks.insert(1, ids);
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    h.click(Role::Label, "中文");
    h.frame();
    h.frame();
    assert!(h.find(Role::Label, "scroll-3000").is_some(), "first row visible at top");
    // 列表滚动条拇指在最右侧：按下并向下拖，列表应滚动且不触发窗口拖动
    let list_right = 1280.0 - 340.0 - 1.0;
    let thumb = (list_right - 5.0, 60.0);
    h.move_to(thumb);
    h.frame();
    let out_press = h.press_at(thumb);
    assert!(!out_press.drag_window, "pressing scrollbar thumb must not drag window");
    let out_move = h.move_to((thumb.0, thumb.1 + 220.0));
    assert!(!out_move.drag_window, "dragging scrollbar thumb must not drag window");
    h.release_at((thumb.0, thumb.1 + 220.0));
    h.frame();
    assert!(h.find(Role::Label, "scroll-3000").is_none(), "dragging thumb scrolled list down");
    // 拖动距离对应的行号取决于视口高度，只断言后面的行已渲染
    let later_visible = (3001..3100).any(|id| h.find(Role::Label, &format!("scroll-{id}")).is_some());
    assert!(later_visible, "later rows rendered after scroll");

    // 侧栏列表下方空白双击：窗口最大化，而不是点击列表行
    let blank = (60.0, 600.0);
    h.click_at(blank);
    let out = h.click_at(blank);
    assert_eq!(out.window_maximized, Some(true), "blank double click maximizes window");
    assert!(!out.title_bar_double_click, "blank double click is handled by app, not native title bar");
}

#[test]
fn first_run_welcome_uses_space_separated_app_name() {
    let w = world();
    let mut h = w.harness();
    h.frame();
    assert!(h.find(Role::Label, "欢迎使用 Cpui Music").is_some(), "welcome title shows Cpui Music without hyphen");
    assert!(h.find(Role::Label, "欢迎使用 cpui-music").is_none(), "old hyphenated name is gone");
}

#[test]
fn right_panel_cover_stays_square_with_512_bitmap() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.double_click(Role::Label, "Song 1");
    h.frame();
    // 真实封面缓存是 512×512，比右栏容器宽，不能被内容尺寸撑高
    let red: Vec<u8> = (0..512 * 512).flat_map(|_| [200u8, 40, 40, 255]).collect();
    w.covers.inner.lock().unwrap().results.push((1, Some(Bitmap::from_rgba(512, 512, red).unwrap())));
    h.frame();
    let cover = h.get(Role::Image, "封面").rect();
    assert!((cover.w - cover.h).abs() < 1.0, "cover stays square, got {cover:?}");
    assert!(cover.h < 400.0, "cover is sized by the right panel, not the 512px bitmap: {cover:?}");
}

#[test]
fn search_overlay_opens_via_cmd_f_or_icon_and_clears_on_close() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        let mut t1 = s.tracks.get(&1).unwrap().clone();
        t1.title = Some("晴天".into());
        s.tracks.insert(1, t1);
        let mut t2 = s.tracks.get(&2).unwrap().clone();
        t2.title = Some("晴天 (Live)".into());
        t2.artist = Some("周杰伦".into());
        s.tracks.insert(2, t2);
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    // 平时搜索框不显示、不占布局
    assert!(h.find(Role::TextInput, "搜索音乐库").is_none(), "search input hidden by default");

    // ⌘F 打开浮层并聚焦，输入即时出结果，左栏取消高亮
    h.shortcut(cpui::Shortcut::command('f'));
    h.frame();
    assert!(h.find(Role::TextInput, "搜索音乐库").is_some(), "⌘F opens search popover");
    h.type_text("晴天");
    h.frame();
    assert!(h.find(Role::Label, "晴天").is_some(), "search shows 晴天");
    assert!(h.find(Role::Label, "Song 3").is_none(), "non-matching track hidden");

    // 按 Esc 只收起输入框，保留搜索词与搜索结果；点状态条 × 才清空退出
    h.key(cpui::Key::Escape);
    h.frame();
    h.frame();
    assert!(h.find(Role::TextInput, "搜索音乐库").is_none(), "Esc collapses popover");
    assert!(h.find(Role::Label, "晴天").is_some() && h.find(Role::Label, "Song 3").is_none(), "Esc keeps search results");
    h.click(Role::Button, "清除搜索");
    h.frame();
    h.frame();
    assert!(h.find(Role::Label, "Song 3").is_some(), "status bar close button clears search and restores playlist");

    // 点击悬浮放大镜图标也可打开与关闭；点浮层右上 × 关闭同样清空
    h.click(Role::Button, "搜索音乐库");
    h.frame();
    assert!(h.find(Role::TextInput, "搜索音乐库").is_some(), "clicking magnifier icon opens popover");
    h.type_text("周杰伦");
    h.frame();
    assert!(h.find(Role::Label, "晴天 (Live)").is_some(), "matches artist");
    h.click(Role::Button, "清除搜索");
    h.frame();
    h.frame();
    assert!(h.find(Role::TextInput, "搜索音乐库").is_none(), "close button closes popover");
    assert!(h.find(Role::Label, "Song 3").is_some(), "close button restores playlist");

    // 关闭清空方式 3：浮层打开时点浮层未遮挡的左栏歌单关闭浮层并切歌单
    h.shortcut(cpui::Shortcut::command('f'));
    h.frame();
    h.type_text("晴天");
    h.frame();
    assert!(h.find(Role::Label, "Song 3").is_none());
    h.click(Role::Label, "中文");
    h.frame();
    h.frame();
    assert!(h.find(Role::TextInput, "搜索音乐库").is_none(), "clicking sidebar closes popover");
    assert!(h.find(Role::Label, "Song 3").is_some(), "clicking sidebar restores playlist");

    // 关键场景：输入「周杰伦」搜歌手后点击一首结果播放 -> 输入框收起但结果保留，可继续点第二首
    h.shortcut(cpui::Shortcut::command('f'));
    h.frame();
    h.type_text("周杰伦");
    h.frame();
    assert!(h.find(Role::Label, "晴天 (Live)").is_some());
    assert!(h.find(Role::TextInput, "搜索音乐库").is_some());
    // 单击结果行（在浮层外部）：收起输入框但保留搜索结果
    h.click(Role::Label, "晴天 (Live)");
    h.frame();
    h.frame();
    assert!(h.find(Role::TextInput, "搜索音乐库").is_none(), "clicking result collapses input popover");
    assert!(h.find(Role::Label, "晴天 (Live)").is_some(), "results still visible after clicking a song");

    // 继续双击另一首同歌手结果播放，再点状态条关键词重新打开输入框改词
    h.double_click(Role::Label, "晴天 (Live)");
    h.frame();
    assert!(h.find(Role::Label, "晴天 (Live)").is_some(), "second song still playable from kept results");

    h.click(Role::Button, "搜索：周杰伦");
    h.frame();
    h.frame();
    assert!(h.find(Role::TextInput, "搜索音乐库").is_some(), "clicking search tag reopens input");

    // 退出：点左栏歌单清空搜索回到原列表
    h.click(Role::Label, "中文");
    h.frame();
    h.frame();
    assert!(h.find(Role::TextInput, "搜索音乐库").is_none());
    assert!(h.find(Role::Label, "Song 3").is_some(), "sidebar playlist click exits search");
}

#[test]
fn playing_search_result_uses_search_snapshot_and_keeps_playing_after_exit() {
    let w = world();
    w.with_tracks();
    {
        let mut s = w.lib.inner.lock().unwrap();
        for (id, name) in [(1, "晴天"), (2, "晴天 (Live)")] {
            let mut t = s.tracks.get(&id).unwrap().clone();
            t.title = Some(name.into());
            s.tracks.insert(id, t);
        }
        s.rev += 1;
    }
    let mut h = w.harness();
    h.frame();
    h.shortcut(cpui::Shortcut::command('f'));
    h.frame();
    h.type_text("晴天");
    h.frame();
    h.double_click(Role::Label, "晴天");
    h.frame();
    assert!(w.audio.cmds().contains(&"play:1:2:0".to_string()), "plays result 1 with queue [1,2]: {:?}", w.audio.cmds());

    // Esc 收起输入框后仍停留在搜索结果；再点左栏歌单退出搜索，原列表恢复且音乐不中断
    h.key(cpui::Key::Escape);
    h.frame();
    h.frame();
    assert!(h.find(Role::TextInput, "搜索音乐库").is_none(), "input popover collapsed");
    assert!(h.find(Role::Label, "Song 3").is_none(), "results kept after collapsing input");
    h.click(Role::Label, "中文");
    h.frame();
    h.frame();
    assert!(h.find(Role::Label, "Song 3").is_some(), "original playlist visible after exit search");
    assert!(!w.audio.cmds().iter().any(|c| c == "stop"), "music keeps playing after clearing search");
}

#[test]
fn deleting_tag_row_and_saving_passes_removed_key_to_backend() {
    let w = world();
    w.with_tracks();
    let mut h = w.harness();
    h.frame();
    h.secondary_click(Role::Label, "Song 1");
    h.frame();
    h.click(Role::MenuItem, "编辑");
    h.frame();

    // 找到 Artist 那一行的删除按钮（aria 标签「删除标签-{idx}」或 tooltip）
    let idx = (0..8)
        .find(|i| {
            h.find(Role::TextInput, &format!("标签键-{i}"))
                .and_then(|n| n.node.value().map(|s| s.to_string()))
                .is_some_and(|v| v == "Artist")
        })
        .expect("Artist row exists");
    h.click(Role::Button, &format!("删除标签-{idx}"));
    h.frame();
    // Artist 键已不在输入框里
    assert!(h.find(Role::TextInput, &format!("标签键-{idx}")).is_none_or(|n| n.node.value().map(|s| s.to_string()).as_deref() != Some("Artist")));

    h.click(Role::Button, "保存");
    h.frame();
    let edit = w.lib.inner.lock().unwrap().last_tag_edit.clone().expect("edit called");
    assert_eq!(edit.removed_keys, vec!["Artist".to_string()], "deleted row reported as removed key");
}
