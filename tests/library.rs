use cpui_music::library::*;
use rusqlite::Connection;
use std::fs;
use std::path::PathBuf;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn setup_lib() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let conn = Connection::open(dir.path().join("test.db")).unwrap();
    init_schema(&conn).unwrap();
    (dir, conn)
}

fn copy_fixture(name: &str, dest_dir: &std::path::Path) -> PathBuf {
    let src = fixtures().join(name);
    let dst = dest_dir.join(name);
    fs::copy(&src, &dst).unwrap();
    dst
}

#[test]
fn scan_indexes_all_formats_with_metadata() {
    let (dir, conn) = setup_lib();
    let music = dir.path().join("music");
    fs::create_dir_all(&music).unwrap();
    for f in ["a.mp3", "a.flac", "a.m4a", "a.ogg", "a.wav"] {
        copy_fixture(f, &music);
    }
    fs::write(music.join("notes.txt"), "not audio").unwrap();
    fs::write(music.join(".hidden.mp3"), "hidden").unwrap();
    let fid = add_folder(&conn, &music).unwrap();
    assert!(scan_folder(&conn, fid, &music).unwrap() > 0);
    let tracks = tracks_in_folder(&conn, fid);
    assert_eq!(tracks.len(), 5, "5 audio formats indexed, hidden/txt skipped");
    let mp3 = tracks.iter().find(|t| t.ext == "mp3").unwrap();
    assert_eq!(mp3.title.as_deref(), Some("Test Song"));
    assert_eq!(mp3.artist.as_deref(), Some("Artist A"));
    assert_eq!(mp3.album.as_deref(), Some("Album X"));
    assert_eq!(mp3.genre.as_deref(), Some("Pop"));
    assert_eq!(mp3.year, Some(2020));
    assert!(mp3.duration_ms >= 500 && mp3.duration_ms <= 700, "duration {}", mp3.duration_ms);
    assert!(mp3.bitrate_kbps.is_some());
    let flac = tracks.iter().find(|t| t.ext == "flac").unwrap();
    assert_eq!(flac.title.as_deref(), Some("Flac Song"));
    assert!(flac.has_embedded_lyrics);
    // 再次扫描：没有变化
    assert_eq!(scan_folder(&conn, fid, &music).unwrap(), 0);
}

#[test]
fn deleting_and_restoring_file_toggles_missing() {
    let (dir, conn) = setup_lib();
    let music = dir.path().join("music");
    fs::create_dir_all(&music).unwrap();
    let p = copy_fixture("a.flac", &music);
    let fid = add_folder(&conn, &music).unwrap();
    scan_folder(&conn, fid, &music).unwrap();
    let t = &tracks_in_folder(&conn, fid)[0];
    assert!(!t.missing);
    // 删除文件后对账
    fs::remove_file(&p).unwrap();
    assert!(reconcile_dir(&conn, fid, &music).unwrap());
    let t = &tracks_in_folder(&conn, fid)[0];
    assert!(t.missing);
    // 放回文件后对账恢复
    copy_fixture("a.flac", &music);
    assert!(reconcile_dir(&conn, fid, &music).unwrap());
    let t = &tracks_in_folder(&conn, fid)[0];
    assert!(!t.missing);
}

#[test]
fn rename_leaves_old_missing_and_adds_new() {
    let (dir, conn) = setup_lib();
    let music = dir.path().join("music");
    fs::create_dir_all(&music).unwrap();
    let p = copy_fixture("a.mp3", &music);
    let fid = add_folder(&conn, &music).unwrap();
    scan_folder(&conn, fid, &music).unwrap();
    let newp = music.join("renamed.mp3");
    fs::rename(&p, &newp).unwrap();
    scan_folder(&conn, fid, &music).unwrap();
    let tracks = tracks_in_folder(&conn, fid);
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks.iter().filter(|t| t.missing).count(), 1);
    assert_eq!(tracks.iter().filter(|t| !t.missing).count(), 1);
}

#[test]
fn folder_nesting_rejected_and_remove_cascades() {
    let (dir, conn) = setup_lib();
    let music = dir.path().join("music");
    let sub = music.join("sub");
    fs::create_dir_all(&sub).unwrap();
    copy_fixture("a.mp3", &music);
    let fid = add_folder(&conn, &music).unwrap();
    assert!(add_folder(&conn, &music).is_err(), "duplicate rejected");
    assert!(add_folder(&conn, &sub).is_err(), "nested rejected");
    scan_folder(&conn, fid, &music).unwrap();
    let pid = create_playlist(&conn, "L1", PlaylistKind::Normal).unwrap();
    let ids: Vec<i64> = tracks_in_folder(&conn, fid).iter().map(|t| t.id).collect();
    playlist_add_tracks(&conn, pid, &ids).unwrap();
    assert_eq!(playlist_tracks(&conn, pid).len(), 1);
    remove_folder(&conn, fid).unwrap();
    assert_eq!(playlist_tracks(&conn, pid).len(), 0, "cascade removes playlist references");
}

#[test]
fn playlist_crud_and_reorder() {
    let (dir, conn) = setup_lib();
    let music = dir.path().join("music");
    fs::create_dir_all(&music).unwrap();
    for f in ["a.mp3", "a.flac", "a.ogg"] {
        copy_fixture(f, &music);
    }
    let fid = add_folder(&conn, &music).unwrap();
    scan_folder(&conn, fid, &music).unwrap();
    let ids: Vec<i64> = tracks_in_folder(&conn, fid).iter().map(|t| t.id).collect();
    let p1 = create_playlist(&conn, "One", PlaylistKind::Normal).unwrap();
    let p2 = create_playlist(&conn, "Two", PlaylistKind::Normal).unwrap();
    let p3 = create_playlist(&conn, "Three", PlaylistKind::Normal).unwrap();
    assert_eq!(list_playlists(&conn).iter().map(|p| p.id).collect::<Vec<_>>(), vec![p1, p2, p3]);
    reorder_playlists(&conn, &[p3, p1, p2]).unwrap();
    assert_eq!(list_playlists(&conn).iter().map(|p| p.id).collect::<Vec<_>>(), vec![p3, p1, p2]);
    playlist_add_tracks(&conn, p1, &ids).unwrap();
    assert_eq!(playlist_track_ids(&conn, p1), ids);
    playlist_move(&conn, p1, 0, 2).unwrap();
    assert_eq!(playlist_track_ids(&conn, p1), vec![ids[1], ids[2], ids[0]]);
    playlist_remove_at(&conn, p1, 1).unwrap();
    assert_eq!(playlist_track_ids(&conn, p1), vec![ids[1], ids[0]]);
    rename_playlist(&conn, p1, "Uno").unwrap();
    assert_eq!(list_playlists(&conn)[1].name, "Uno");
    delete_playlist(&conn, p1).unwrap();
    assert_eq!(list_playlists(&conn).len(), 2);
}

fn smart_setup() -> (tempfile::TempDir, Connection, i64) {
    let (dir, conn) = setup_lib();
    let music = dir.path().join("music");
    fs::create_dir_all(&music).unwrap();
    for f in ["a.mp3", "a.flac", "a.m4a", "a.ogg", "a.wav"] {
        copy_fixture(f, &music);
    }
    let fid = add_folder(&conn, &music).unwrap();
    scan_folder(&conn, fid, &music).unwrap();
    (dir, conn, fid)
}

fn cond(field: Field, op: Op, value: serde_json::Value) -> Condition {
    Condition { field, op, value }
}

#[test]
fn smart_rule_filters_by_genre_and_logic() {
    let (_dir, conn, _fid) = smart_setup();
    let sp = create_playlist(&conn, "Pop", PlaylistKind::Smart).unwrap();
    let now = 1_000_000_000i64;
    // genre equals "Pop" → only mp3
    let mut rule = Rule { match_logic: MatchLogic::All, conditions: vec![cond(Field::Genre, Op::Equals, "pop".into())], ..Rule::default() };
    save_rule(&conn, sp, &rule).unwrap();
    let got = smart_playlist_tracks(&conn, sp, now);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].ext, "mp3");
    // ANY: genre equals Pop OR title contains flac
    rule.match_logic = MatchLogic::Any;
    rule.conditions = vec![
        cond(Field::Genre, Op::Equals, "Pop".into()),
        cond(Field::Title, Op::Contains, "flac".into()),
    ];
    save_rule(&conn, sp, &rule).unwrap();
    let got = smart_playlist_tracks(&conn, sp, now);
    assert_eq!(got.len(), 2);
    // ALL: impossible combination → empty
    rule.match_logic = MatchLogic::All;
    save_rule(&conn, sp, &rule).unwrap();
    assert!(smart_playlist_tracks(&conn, sp, now).is_empty());
}

#[test]
fn smart_rule_range_sort_limit_and_missing() {
    let (_dir, conn, _fid) = smart_setup();
    let sp = create_playlist(&conn, "S", PlaylistKind::Smart).unwrap();
    let now = 1_000_000_000i64;
    let rule = Rule {
        match_logic: MatchLogic::All,
        conditions: vec![cond(Field::DurationMs, Op::InRange, serde_json::json!([100, 10000]))],
        sort: Sort { field: cpui_music::ports::ColumnId::Title, direction: Direction::Asc },
        limit: Some(3),
        ..Rule::default()
    };
    save_rule(&conn, sp, &rule).unwrap();
    let got = smart_playlist_tracks(&conn, sp, now);
    assert_eq!(got.len(), 3, "limit applied");
    let titles: Vec<_> = got.iter().map(|t| t.title.clone().unwrap_or_default()).collect();
    let mut sorted = titles.clone();
    sorted.sort();
    assert_eq!(titles, sorted, "sorted by title asc: {titles:?}");
    // 把 mp3 置缺失：其标题 "Test Song" 不在前 3 结果中，换成 limit 5 验证缺失不出现
    let rule5 = Rule { limit: None, ..rule.clone() };
    save_rule(&conn, sp, &rule5).unwrap();
    assert_eq!(smart_playlist_tracks(&conn, sp, now).len(), 5);
    conn.execute("UPDATE tracks SET missing = 1 WHERE ext = 'mp3'", []).unwrap();
    let got = smart_playlist_tracks(&conn, sp, now);
    assert_eq!(got.len(), 4);
    assert!(got.iter().all(|t| t.ext != "mp3"));
}

#[test]
fn smart_rule_sort_uses_file_dates_like_track_columns() {
    use cpui_music::ports::ColumnId;
    let (_dir, conn, _fid) = smart_setup();
    let sp = create_playlist(&conn, "S", PlaylistKind::Smart).unwrap();
    let now = 1_000_000_000i64;
    conn.execute("UPDATE tracks SET created_at = id * 100, modified_at = 10000 - id * 100, date_added = 500 + id", []).unwrap();
    let base = Rule { conditions: vec![cond(Field::DurationMs, Op::Greater, serde_json::json!(0))], ..Rule::default() };
    for (col, want) in [
        (ColumnId::AddedAt, vec![1, 2, 3, 4, 5]),
        (ColumnId::DateCreated, vec![1, 2, 3, 4, 5]),
        (ColumnId::DateModified, vec![5, 4, 3, 2, 1]),
    ] {
        let rule = Rule { sort: Sort { field: col, direction: Direction::Asc }, ..base.clone() };
        save_rule(&conn, sp, &rule).unwrap();
        let got = smart_playlist_tracks(&conn, sp, now);
        let ids: Vec<i64> = got.iter().map(|t| t.id).collect();
        let mut expected = want.clone();
        expected.sort_by_key(|id| {
            let t = get_track(&conn, *id).unwrap();
            match col {
                ColumnId::AddedAt => t.date_added,
                ColumnId::DateCreated => t.created_at,
                _ => t.modified_at,
            }
        });
        assert_eq!(ids, expected, "smart sort by {col:?}");
        let pl = Playlist { id: sp, name: "S".into(), kind: PlaylistKind::Smart, position: 0 };
        let summaries: Vec<i64> = track_summaries_for(&conn, &pl, now, None).iter().map(|t| t.id).collect();
        assert_eq!(summaries, expected, "smart summary sort by {col:?}");
        let queue = playlist_track_ids_for(&conn, &pl, None);
        assert_eq!(queue, expected, "smart queue sort by {col:?}");
    }
}

#[test]
fn smart_rule_text_escaping_and_time_fields() {
    let (_dir, conn, _fid) = smart_setup();
    let sp = create_playlist(&conn, "S", PlaylistKind::Smart).unwrap();
    let now = 1_000_000_000i64;
    // 文件名含 % 也不应匹配所有；用 "%" 字面量做包含：无曲目
    let rule = Rule {
        conditions: vec![cond(Field::Title, Op::Contains, "%".into())],
        ..Rule::default()
    };
    save_rule(&conn, sp, &rule).unwrap();
    assert!(smart_playlist_tracks(&conn, sp, now).is_empty(), "LIKE wildcard escaped");
    // 从未播放：last_played_at 为空
    let rule = Rule { conditions: vec![cond(Field::LastPlayedAt, Op::IsEmpty, serde_json::Value::Null)], ..Rule::default() };
    save_rule(&conn, sp, &rule).unwrap();
    assert_eq!(smart_playlist_tracks(&conn, sp, now).len(), 5);
    // 记录一次播放后：最近 1 天内 = 1 首
    let first = smart_playlist_tracks(&conn, sp, now).first().unwrap().id;
    record_play(&conn, first, now - 3600).unwrap();
    let rule = Rule { conditions: vec![cond(Field::LastPlayedAt, Op::WithinDays, serde_json::json!(1))], ..Rule::default() };
    save_rule(&conn, sp, &rule).unwrap();
    let got = smart_playlist_tracks(&conn, sp, now);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id, first);
    assert_eq!(got[0].play_count, 1);
    assert_eq!(got[0].last_played_at, Some(now - 3600));
    record_skip(&conn, first).unwrap();
    assert_eq!(get_track(&conn, first).unwrap().skip_count, 1);
    // 早于 1 天前：该曲 3600 秒前不算
    let rule = Rule { conditions: vec![cond(Field::LastPlayedAt, Op::BeforeDaysAgo, serde_json::json!(1))], ..Rule::default() };
    save_rule(&conn, sp, &rule).unwrap();
    assert!(smart_playlist_tracks(&conn, sp, now).is_empty());
    // folder contains
    let dir_str = get_track(&conn, first).unwrap().dir;
    let rule = Rule { conditions: vec![cond(Field::Folder, Op::Contains, dir_str.to_lowercase().into())], ..Rule::default() };
    save_rule(&conn, sp, &rule).unwrap();
    assert_eq!(smart_playlist_tracks(&conn, sp, now).len(), 5);
}

#[test]
fn corrupt_rule_json_is_treated_as_empty() {
    let (_dir, conn, _fid) = smart_setup();
    let sp = create_playlist(&conn, "Bad", PlaylistKind::Smart).unwrap();
    conn.execute("UPDATE smart_rules SET rules_json = '{not json' WHERE playlist_id = ?1", [sp]).unwrap();
    assert!(load_rule(&conn, sp).is_none());
    assert!(smart_playlist_tracks(&conn, sp, 0).is_empty());
}

#[test]
fn settings_roundtrip() {
    let (_dir, conn) = setup_lib();
    assert_eq!(get_setting(&conn, "k"), None);
    set_setting(&conn, "k", "v").unwrap();
    set_setting(&conn, "k", "v2").unwrap();
    assert_eq!(get_setting(&conn, "k").as_deref(), Some("v2"));
}

#[test]
fn numeric_conditions_reject_text_values_and_non_numeric_fields() {
    let (_dir, conn, _fid) = smart_setup();
    let sp = create_playlist(&conn, "S", PlaylistKind::Smart).unwrap();
    // 数值字段传入文本值：不匹配（当空规则），不报错、不把所有曲目错误捞出来
    let rule = Rule { conditions: vec![cond(Field::Year, Op::Equals, "2020".into())], ..Rule::default() };
    save_rule(&conn, sp, &rule).unwrap();
    assert_eq!(smart_playlist_tracks(&conn, sp, 0).is_empty(), true, "text value on numeric field does not match");
    let ok_num = Rule { conditions: vec![cond(Field::Year, Op::Equals, serde_json::json!(2020))], ..Rule::default() };
    save_rule(&conn, sp, &ok_num).unwrap();
    assert_eq!(smart_playlist_tracks(&conn, sp, 0).len(), 1);
    // 字段与操作符不匹配（数值字段用包含）：视为空规则
    let bad_op = Rule { conditions: vec![cond(Field::Year, Op::Contains, "20".into())], ..Rule::default() };
    save_rule(&conn, sp, &bad_op).unwrap();
    assert!(smart_playlist_tracks(&conn, sp, 0).is_empty());
}

#[test]
fn bitrate_parsed_in_kbps_not_zero_and_reparse_fixes_legacy_rows() {
    let (dir, conn) = setup_lib();
    let music = dir.path().join("music");
    std::fs::create_dir_all(&music).unwrap();
    copy_fixture("a.mp3", &music);
    copy_fixture("a.wav", &music);
    let fid = add_folder(&conn, &music).unwrap();
    scan_folder(&conn, fid, &music).unwrap();
    let tracks = tracks_in_folder(&conn, fid);
    assert_eq!(tracks.len(), 2);
    for t in &tracks {
        assert!(t.bitrate_kbps.unwrap_or(0) >= 50, "expected kbps >= 50, got {:?} for {}", t.bitrate_kbps, t.ext);
    }
    let mp3 = tracks.iter().find(|t| t.ext == "mp3").unwrap();
    assert!(mp3.bitrate_kbps.unwrap() > 50 && mp3.bitrate_kbps.unwrap() < 500);

    // 模拟早期版本把 kbps 误除以 1000 后入库了 0K，重新 init_schema 后该行被标记重解析（size=-1），再扫恢复
    conn.execute("UPDATE tracks SET bitrate_kbps = 0 WHERE id = ?1", rusqlite::params![mp3.id]).unwrap();
    // 删掉迁移标记模拟尚未升级过的老库，重跑 init_schema 触发一次性修复
    conn.execute("DELETE FROM settings WHERE key = 'bitrate_unit_fix'", []).unwrap();
    init_schema(&conn).unwrap();
    let reloaded = get_track(&conn, mp3.id).unwrap();
    scan_folder(&conn, fid, &music).unwrap();
    assert!(get_track(&conn, mp3.id).unwrap().bitrate_kbps.unwrap_or(0) >= 50);
    let _ = reloaded;
}

#[test]
fn tag_write_updates_embedded_metadata_for_mp3_flac_and_m4a() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a.mp3", "a.flac", "a.m4a"] {
        let p = copy_fixture(name, dir.path());
        cpui_music::files::write_tags(
            &p,
            &cpui_music::ports::TagEdit {
                entries: ["Title", "Artist", "Album", "Genre", "Year", "TrackNumber"]
                    .into_iter()
                    .zip(["新标题", "新歌手", "新专辑", "Rock", "2024", "7"])
                    .map(|(k, v)| cpui_music::ports::TagEntry { key: k.into(), value: v.into() })
                    .chain(std::iter::once(cpui_music::ports::TagEntry { key: "CustomMood".into(), value: "chill-42".into() }))
                    .collect(),
                removed_keys: Vec::new(),
            },
        )
        .unwrap_or_else(|e| panic!("write_tags failed for {name}: {e}"));
        let meta = parse_track_meta(&p).expect("reparse after tag write");
        assert_eq!(meta.title.as_deref(), Some("新标题"), "title written in {name}");
        assert_eq!(meta.artist.as_deref(), Some("新歌手"), "artist written in {name}");
        assert_eq!(meta.album.as_deref(), Some("新专辑"), "album written in {name}");
        assert_eq!(meta.genre.as_deref(), Some("Rock"), "genre written in {name}");
        assert_eq!(meta.year, Some(2024), "year written in {name}");
        assert_eq!(meta.track_no, Some(7), "track_no written in {name}");
        assert!(meta.duration_ms > 0, "audio stream still readable after tag write ({name})");
        let entries = cpui_music::files::read_tag_entries(&p);
        assert!(entries.iter().any(|e| e.key.eq_ignore_ascii_case("CustomMood") && e.value == "chill-42"), "custom key persisted in {name}: {entries:?}");
    }
}

#[test]
fn relocate_track_keeps_id_and_playlist_membership_and_updates_path() {
    let (dir, conn) = setup_lib();
    let music = dir.path().join("music");
    fs::create_dir_all(&music).unwrap();
    let p = copy_fixture("a.mp3", &music);
    let fid = add_folder(&conn, &music).unwrap();
    scan_folder(&conn, fid, &music).unwrap();
    let before = all_tracks(&conn);
    assert_eq!(before.len(), 1);
    let tid = before[0].id;
    let pid = create_playlist(&conn, "收藏", PlaylistKind::Normal).unwrap();
    playlist_add_tracks(&conn, pid, &[tid]).unwrap();

    let new_path = music.join("改名后的歌.mp3");
    fs::rename(&p, &new_path).unwrap();
    relocate_track(&conn, tid, &new_path).unwrap();

    let after = get_track(&conn, tid).unwrap();
    assert_eq!(after.id, tid, "track id preserved");
    assert_eq!(after.file_name, "改名后的歌.mp3");
    assert!(!after.missing);
    assert_eq!(playlist_track_ids(&conn, pid), vec![tid], "playlist membership preserved without duplicate row");
}

#[test]
fn track_summaries_and_ids_respect_sort_spec_for_library_and_normal_playlists() {
    use cpui_music::ports::{ColumnId, TrackSort};
    let (dir, conn) = setup_lib();
    let music = dir.path().join("music");
    fs::create_dir_all(&music).unwrap();
    let fid = add_folder(&conn, &music).unwrap();
    for f in ["a.mp3", "a.flac", "a.m4a"] {
        copy_fixture(f, &music);
    }
    scan_folder(&conn, fid, &music).unwrap();

    let lib_pl = builtin_library_playlist();
    let asc = track_summaries_for(&conn, &lib_pl, 1_800_000_000, Some(TrackSort { column: ColumnId::Bitrate, descending: false }));
    let desc = track_summaries_for(&conn, &lib_pl, 1_800_000_000, Some(TrackSort { column: ColumnId::Bitrate, descending: true }));
    assert!(asc.first().unwrap().bitrate_kbps <= asc.last().unwrap().bitrate_kbps, "bitrate ascending");
    assert_eq!(asc.len(), 3, "all three tracks returned");
    assert!(asc.first().unwrap().bitrate_kbps <= desc.first().unwrap().bitrate_kbps);
    assert_eq!(playlist_track_ids_for(&conn, &lib_pl, Some(TrackSort { column: ColumnId::Bitrate, descending: true })), desc.iter().map(|t| t.id).collect::<Vec<_>>());
}

#[test]
fn search_tracks_matches_multiword_across_fields_and_escapes_wildcards() {
    use cpui_music::ports::{ColumnId, TrackSort};
    let (dir, conn) = setup_lib();
    let music = dir.path().join("music");
    fs::create_dir_all(&music).unwrap();
    let fid = add_folder(&conn, &music).unwrap();
    for (file, title, artist, album) in [
        ("周杰伦 - 晴天.flac", Some("晴天"), Some("周杰伦"), Some("叶惠美")),
        ("未标歌手_100%live.mp3", None, None, None),
        ("另一个晴天翻唱.mp3", Some("晴天"), Some("某人"), Some("翻唱集")),
    ] {
        conn.execute(
            "INSERT INTO tracks(folder_id, path, dir, file_name, ext, size, mtime_ns, title, artist, album, duration_ms, missing, added_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'mp3', 1, 1, ?5, ?6, ?7, 200000, 0, 1, 1)",
            rusqlite::params![fid, music.join(file).to_string_lossy().to_string(), music.to_string_lossy().to_string(), file, title, artist, album],
        )
        .unwrap();
    }
    // 文件已缺失的行不参与搜索：查重不应把已删文件当成「本地已有」
    conn.execute(
        "INSERT INTO tracks(folder_id, path, dir, file_name, ext, size, mtime_ns, title, artist, duration_ms, missing, added_at, updated_at)
         VALUES (?1, '/m/gone.flac', '/m', 'gone.flac', 'flac', 1, 1, '晴天', '周杰伦', 200000, 1, 1, 1)",
        [fid],
    )
    .unwrap();

    assert_eq!(search_tracks(&conn, "晴天", None).len(), 2, "missing rows excluded");
    assert_eq!(search_tracks(&conn, "周杰伦", None).len(), 1);
    // 文件名兜底：无标签时按文件名命中
    let r = search_tracks(&conn, "未标歌手", None);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].title_text.as_ref(), "未标歌手_100%live.mp3");
    // 分词 AND：跨字段组合「叶惠美 晴天」命中，「叶惠美 稻香」不命中
    assert_eq!(search_tracks(&conn, "叶惠美 晴天", None).len(), 1);
    assert!(search_tracks(&conn, "叶惠美 稻香", None).is_empty());
    // LIKE 通配符转义：% 与 _ 按字面匹配，不当作通配符
    assert_eq!(search_tracks(&conn, "100%", None).len(), 1);
    assert_eq!(search_tracks(&conn, "手_100", None).len(), 1);
    assert!(search_tracks(&conn, "手%100", None).is_empty(), "_ must not match arbitrary char after escaping");
    assert!(search_tracks(&conn, "   ", None).is_empty());
    let asc = search_tracks(&conn, "晴天", Some(TrackSort { column: ColumnId::Title, descending: true }));
    assert_eq!(asc.len(), 2);
}

#[test]
fn tag_edit_removed_row_deletes_key_from_file() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a.mp3", "a.flac", "a.m4a"] {
        let p = copy_fixture(name, dir.path());
        // 先写入自定义标签与 Album
        cpui_music::files::write_tags(
            &p,
            &cpui_music::ports::TagEdit {
                entries: vec![
                    cpui_music::ports::TagEntry { key: "Album".into(), value: "ToBeDeletedAlbum".into() },
                    cpui_music::ports::TagEntry { key: "CustomMood".into(), value: "chill".into() },
                ],
                removed_keys: Vec::new(),
            },
        )
        .unwrap();
        assert!(cpui_music::files::read_tag_entries(&p).iter().any(|e| e.key.eq_ignore_ascii_case("CustomMood")));

        // 用户在弹窗里删除了 CustomMood 这一行，Album 保留
        let edit = cpui_music::ports::TagEdit {
            entries: vec![cpui_music::ports::TagEntry { key: "Album".into(), value: "Kept".into() }],
            removed_keys: vec!["CustomMood".into()],
        };
        cpui_music::files::write_tags(&p, &edit).unwrap();
        let entries = cpui_music::files::read_tag_entries(&p);
        assert!(!entries.iter().any(|e| e.key.eq_ignore_ascii_case("CustomMood")), "removed custom key deleted from {name}: {entries:?}");
        assert!(entries.iter().any(|e| e.key == "Album" && e.value == "Kept"), "kept key preserved in {name}");
    }
}
