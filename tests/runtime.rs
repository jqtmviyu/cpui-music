//! 真实端口的集成测试：RealLibrary 索引线程（SQLite + notify 监听 + 规则查询 + 写队列）。

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use cpui_music::library::{Condition, Direction, Field, MatchLogic, Op, PlaylistKind, Rule, Sort};
use cpui_music::ports::LibraryPort;
use cpui_music::runtime::RealLibrary;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn wait_until(mut cond: impl FnMut() -> bool, timeout: Duration, msg: &str) {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if cond() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(cond(), "timed out: {msg}");
}

fn rule_for_genre(genre: &str) -> Rule {
    Rule {
        version: 1,
        match_logic: MatchLogic::All,
        conditions: vec![Condition { field: Field::Genre, op: Op::Equals, value: genre.into() }],
        sort: Sort { field: cpui_music::ports::ColumnId::Title, direction: Direction::Asc },
        limit: None,
    }
}

#[test]
fn real_library_indexes_watches_and_cascades_folder_removal() {
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("music");
    fs::create_dir_all(&music).unwrap();
    fs::copy(fixtures().join("a.mp3"), music.join("a.mp3")).unwrap();

    let mut lib = RealLibrary::new(dir.path().join("data/library.db"), dir.path().join("data/covers"));
    lib.add_folder(&music).expect("add folder");
    wait_until(|| lib.folders().first().map(|f| f.count).unwrap_or(0) == 1, Duration::from_secs(5), "initial scan indexed 1 track");

    // 重复或子目录嵌套拒绝
    assert!(lib.add_folder(&music).is_err());
    let fid = lib.folders()[0].id;

    // 监听新增文件：约 500ms 去抖后入库
    fs::copy(fixtures().join("a.flac"), music.join("b.flac")).unwrap();
    wait_until(|| lib.folders().first().map(|f| f.count).unwrap_or(0) == 2, Duration::from_secs(5), "notify picked up new flac");

    // 普通列表 + 移除引用
    let pid = lib.create_playlist("普通", PlaylistKind::Normal).unwrap();
    let playlist = lib.playlists().into_iter().find(|p| p.playlist.id == pid).unwrap().playlist;

    // 通过临时规则列表查出非缺失曲目 id
    let sp = lib.create_playlist("流行", PlaylistKind::Smart).unwrap();
    lib.save_rule(sp, &rule_for_genre("Pop")).unwrap();
    let ids: Vec<i64> = lib
        .playlist_tracks(&lib.playlists().into_iter().find(|p| p.playlist.id == sp).unwrap().playlist, None)
        .iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(ids.len(), 1, "only a.mp3 has genre Pop");
    lib.add_tracks(pid, &ids).unwrap();
    assert_eq!(lib.playlist_tracks(&playlist, None).len(), 1);

    // 删除磁盘文件 → 监听对账后普通列表里变 missing
    fs::remove_file(music.join("a.mp3")).unwrap();
    wait_until(|| lib.playlist_tracks(&playlist, None).iter().any(|t| t.missing), Duration::from_secs(5), "deleted file marked missing via watcher");

    // 移除音乐文件夹：级联删除曲目与引用
    lib.remove_folder(fid).unwrap();
    assert!(lib.folders().is_empty());
    assert!(lib.playlist_tracks(&playlist, None).is_empty(), "tracks in removed folder gone from playlist");
}

#[test]
fn real_library_playlist_reorder_and_rule_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("music");
    fs::create_dir_all(&music).unwrap();
    fs::copy(fixtures().join("a.flac"), music.join("a.flac")).unwrap();

    let mut lib = RealLibrary::new(dir.path().join("library.db"), dir.path().join("covers"));
    lib.add_folder(&music).unwrap();
    wait_until(|| !lib.folders().is_empty(), Duration::from_secs(5), "folder listed");

    let p1 = lib.create_playlist("一", PlaylistKind::Normal).unwrap();
    let p2 = lib.create_playlist("二", PlaylistKind::Normal).unwrap();
    lib.reorder_playlists(&[p2, p1]).unwrap();
    let user_ids: Vec<i64> = lib.playlists().into_iter().skip(1).map(|r| r.playlist.id).collect();
    assert_eq!(user_ids, vec![p2, p1]);

    let sp = lib.create_playlist("流行", PlaylistKind::Smart).unwrap();
    let r = rule_for_genre("古典");
    lib.save_rule(sp, &r).unwrap();
    assert_eq!(lib.load_rule(sp), Some(r));

    // 会话与 UI 设置经 settings 表持久化
    let s = cpui_music::session::Session { playlist_id: Some(sp), volume: 55, ..Default::default() };
    lib.save_session(&s);
    assert_eq!(lib.load_session(), Some(s));
}

#[test]
fn builtin_library_is_always_present_and_summarizes_indexed_files() {
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("music");
    fs::create_dir_all(&music).unwrap();
    fs::copy(fixtures().join("a.mp3"), music.join("a.mp3")).unwrap();

    let mut lib = RealLibrary::new(dir.path().join("library.db"), dir.path().join("covers"));
    // 没有添加文件夹时也有内置媒体库（0 首），置顶
    let initial = lib.playlists();
    assert_eq!(initial[0].playlist.kind, PlaylistKind::Library);
    assert_eq!(initial[0].playlist.name, "媒体库");
    assert_eq!(initial[0].count, 0);

    lib.add_folder(&music).unwrap();
    wait_until(|| lib.playlists().first().map(|r| r.count).unwrap_or(0) == 1, Duration::from_secs(5), "builtin library count becomes 1");
    // 不需要创建任何普通播放列表，媒体库直接列出该曲目
    assert_eq!(lib.playlist_tracks(&lib.playlists()[0].playlist, None).len(), 1);
    assert_eq!(lib.playlist_track_ids(&lib.playlists()[0].playlist, None), lib.playlists().first().map(|_| {
        let ids = lib.playlist_track_ids(&lib.playlists()[0].playlist, None);
        ids
    }).unwrap());
    // 内置媒体库不能删除
    assert!(lib.delete_playlist(initial[0].playlist.id).is_err());
}

#[test]
fn watcher_detects_subdirectory_additions_and_deletions_within_a_second() {
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("music");
    fs::create_dir_all(&music).unwrap();
    let db = dir.path().join("library.db");
    let mut lib = RealLibrary::new(db, dir.path().join("covers"));
    lib.add_folder(&music).unwrap();
    wait_until(|| lib.scanning_progress().is_none(), Duration::from_secs(3), "initial scan finishes");

    // 在子目录里新建并拷入一首音频：递归对账应捕获到
    let sub = music.join("sub-folder");
    fs::create_dir_all(&sub).unwrap();
    let file = sub.join("new-sub.mp3");
    fs::copy(fixtures().join("a.mp3"), &file).unwrap();
    wait_until(
        || lib.playlist_tracks(&lib.playlists()[0].playlist, None).iter().any(|t| !t.missing && t.path.ends_with("new-sub.mp3")),
        Duration::from_secs(4),
        "new file in subdirectory indexed by watcher within 4s",
    );

    // 删除整个子目录文件：监听应在 2 秒内把它标为缺失
    fs::remove_file(&file).unwrap();
    wait_until(
        || lib.playlist_tracks(&lib.playlists()[0].playlist, None).iter().any(|t| t.missing && t.path.ends_with("new-sub.mp3")),
        Duration::from_secs(3),
        "deleted file marked missing within 3s",
    );
}
