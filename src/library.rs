//! 音乐库核心：SQLite schema、扫描对账、播放列表与智能规则查询。

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

/// 支持的音频扩展名（小写）。
pub const AUDIO_EXTS: [&str; 5] = ["mp3", "flac", "m4a", "ogg", "wav"];

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// 曲目记录。
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub id: i64,
    pub path: String,
    pub dir: String,
    pub file_name: String,
    pub ext: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub track_no: Option<i64>,
    pub disc_no: Option<i64>,
    pub duration_ms: i64,
    pub bitrate_kbps: Option<i64>,
    pub sample_rate: Option<i64>,
    pub has_embedded_cover: bool,
    pub has_embedded_lyrics: bool,
    pub missing: bool,
    pub added_at: i64,
    /// 文件添加时间（macOS 访达 Date Added，无则用文件创建时间），Unix 秒。
    pub date_added: i64,
    /// 文件创建时间（birthtime），Unix 秒。
    pub created_at: i64,
    /// 文件最后修改时间（mtime），Unix 秒。
    pub modified_at: i64,
    pub updated_at: i64,
    pub play_count: i64,
    pub skip_count: i64,
    pub last_played_at: Option<i64>,
}

/// 播放列表种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistKind {
    Normal,
    Smart,
    /// 内置媒体库：汇总索引库全部曲目，不写入 playlists 表。
    Library,
}

impl PlaylistKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PlaylistKind::Normal => "normal",
            PlaylistKind::Smart => "smart",
            PlaylistKind::Library => "library",
        }
    }
    pub fn from_str(s: &str) -> PlaylistKind {
        match s {
            "smart" => PlaylistKind::Smart,
            "library" => PlaylistKind::Library,
            _ => PlaylistKind::Normal,
        }
    }
}

/// 内置媒体库歌单的固定 id（不在数据库 playlists 表中出现）。
pub const BUILTIN_LIBRARY_PLAYLIST_ID: i64 = 0;

/// 内置媒体库显示名：随当前界面语言变化（曲库中不存这条名字）。
pub fn builtin_library_name() -> &'static str {
    crate::i18n::tr(crate::i18n::Key::BuiltinLibrary)
}

/// 构造内置媒体库歌单条目，固定排在左栏最上面。
pub fn builtin_library_playlist() -> Playlist {
    Playlist { id: BUILTIN_LIBRARY_PLAYLIST_ID, name: builtin_library_name().into(), kind: PlaylistKind::Library, position: -1 }
}

/// 左栏的播放列表条目。
#[derive(Debug, Clone, PartialEq)]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub kind: PlaylistKind,
    pub position: i64,
}

/// 从 `lofty` 解析出的曲目元数据（不含 id 与统计）。
#[derive(Debug, Clone, PartialEq)]
pub struct TrackMeta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub track_no: Option<i64>,
    pub disc_no: Option<i64>,
    pub duration_ms: i64,
    pub bitrate_kbps: Option<i64>,
    pub sample_rate: Option<i64>,
    pub has_embedded_cover: bool,
    pub has_embedded_lyrics: bool,
}

/// 建立 schema（幂等）。
pub fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         PRAGMA foreign_keys=ON;
         CREATE TABLE IF NOT EXISTS folders (
           id INTEGER PRIMARY KEY,
           path TEXT NOT NULL UNIQUE,
           added_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS tracks (
           id INTEGER PRIMARY KEY,
           folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
           path TEXT NOT NULL UNIQUE,
           dir TEXT NOT NULL,
           file_name TEXT NOT NULL,
           ext TEXT NOT NULL,
           size INTEGER NOT NULL,
           mtime_ns INTEGER NOT NULL,
           title TEXT, artist TEXT, album TEXT, album_artist TEXT,
           genre TEXT, year INTEGER, track_no INTEGER, disc_no INTEGER,
           duration_ms INTEGER NOT NULL,
           bitrate_kbps INTEGER, sample_rate INTEGER,
           has_embedded_cover INTEGER NOT NULL DEFAULT 0,
           has_embedded_lyrics INTEGER NOT NULL DEFAULT 0,
           missing INTEGER NOT NULL DEFAULT 0,
           added_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL,
           play_count INTEGER NOT NULL DEFAULT 0,
           skip_count INTEGER NOT NULL DEFAULT 0,
           last_played_at INTEGER
         );
         CREATE INDEX IF NOT EXISTS tracks_dir ON tracks(dir);
         CREATE INDEX IF NOT EXISTS tracks_folder ON tracks(folder_id);
         CREATE TABLE IF NOT EXISTS playlists (
           id INTEGER PRIMARY KEY,
           name TEXT NOT NULL,
           kind TEXT NOT NULL CHECK (kind IN ('normal', 'smart')),
           position INTEGER NOT NULL,
           created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS playlist_items (
           playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
           position INTEGER NOT NULL,
           track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
           PRIMARY KEY (playlist_id, position)
         );
         CREATE INDEX IF NOT EXISTS playlist_items_track ON playlist_items(track_id);
         CREATE TABLE IF NOT EXISTS smart_rules (
           playlist_id INTEGER PRIMARY KEY REFERENCES playlists(id) ON DELETE CASCADE,
           rules_json TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS settings (
           key TEXT PRIMARY KEY,
           value TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         INSERT OR IGNORE INTO meta(key, value) VALUES ('schema_version', '1');",
    )?;
    // 早期版本误把 lofty 的 kbps 又除以了 1000，标记这些行下次扫描时重解析
    let need_fix = get_setting(conn, "bitrate_unit_fix").is_none();
    if need_fix {
        set_setting(conn, "bitrate_unit_fix", "1")?;

        conn.execute("UPDATE tracks SET size = -1 WHERE bitrate_kbps < 10", [])?;
    }
    // 补齐文件日期列（date_added / created_at / modified_at），首次升级时触发 size=-1 让对账重解析回填
    add_column_if_missing(conn, "date_added", "INTEGER NOT NULL DEFAULT 0")?;
    add_column_if_missing(conn, "created_at", "INTEGER NOT NULL DEFAULT 0")?;
    add_column_if_missing(conn, "modified_at", "INTEGER NOT NULL DEFAULT 0")?;
    if get_setting(conn, "fs_dates_backfilled").is_none() {
        set_setting(conn, "fs_dates_backfilled", "1")?;
        conn.execute("UPDATE tracks SET size = -1 WHERE modified_at = 0", [])?;
    }
    Ok(())
}

// ---------------------------------------------------------------- 扫描与对账

fn add_column_if_missing(conn: &Connection, name: &str, def_sql: &str) -> rusqlite::Result<()> {
    let exists = conn
        .prepare("PRAGMA table_info(tracks)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .filter_map(|r| r.ok())
        .any(|n| n == name);
    if !exists {
        conn.execute_batch(&format!("ALTER TABLE tracks ADD COLUMN {name} {def_sql}"))?;
    }
    Ok(())
}

/// 用 lofty 解析文件的标签与属性（不读取封面数据）。
pub fn parse_track_meta(path: &Path) -> Option<TrackMeta> {
    use lofty::config::ParseOptions;
    use lofty::file::TaggedFileExt;
    use lofty::prelude::*;
    use lofty::probe::Probe;

    let probe = Probe::open(path).ok()?.guess_file_type().ok()?;
    let tagged = probe.options(ParseOptions::new().read_cover_art(false)).read().ok()?;
    let props = tagged.properties();
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
    let s = |v: Option<std::borrow::Cow<'_, str>>| v.map(|x| x.trim().to_string()).filter(|x| !x.is_empty());
    let (title, artist, album, genre) = match tag {
        Some(t) => (
            s(t.title()),
            s(t.artist()),
            s(t.album()),
            s(t.genre()),
        ),
        None => (None, None, None, None),
    };
    let album_artist = tag.and_then(|t| s(t.get_string(ItemKey::AlbumArtist).map(std::borrow::Cow::Borrowed)));
    let year = tag.and_then(|t| {
        let s = t.get_string(ItemKey::Year).or_else(|| t.get_string(ItemKey::RecordingDate))?;
        let digits: String = s.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse::<i64>().ok()
    });
    let track_no = tag.and_then(|t| t.track()).map(|n| n as i64);
    let disc_no = tag.and_then(|t| t.disk()).map(|n| n as i64);
    let has_embedded_cover = tag.is_some_and(|t| t.picture_count() > 0) || embedded_picture_present(path);
    let has_embedded_lyrics = tag.is_some_and(|t| {
        t.get_string(ItemKey::Lyrics).is_some() || t.get_string(ItemKey::UnsyncLyrics).is_some()
    });
    let duration_ms = props.duration().as_millis() as i64;
    // lofty 的 audio_bitrate 本身单位就是 kbps，不再除以 1000
    let bitrate_kbps = props.audio_bitrate().or(props.overall_bitrate()).filter(|b| *b > 0).map(|b| b as i64);
    let sample_rate = props.sample_rate().map(|r| r as i64);
    Some(TrackMeta {
        title,
        artist,
        album,
        album_artist,
        genre,
        year,
        track_no,
        disc_no,
        duration_ms,
        bitrate_kbps,
        sample_rate,
        has_embedded_cover,
        has_embedded_lyrics,
    })
}

/// 轻量判断文件是否含内嵌图片帧：开启封面读取、关闭音频属性计算，检查所有标签块的图片列表。
fn embedded_picture_present(path: &Path) -> bool {
    use lofty::file::TaggedFileExt;
    lofty::probe::Probe::open(path)
        .ok()
        .and_then(|p| p.options(lofty::config::ParseOptions::new().read_properties(false).read_cover_art(true)).read().ok())
        .is_some_and(|t| t.tags().iter().any(|tag| !tag.pictures().is_empty()))
}

/// 文件三个日期（Unix 秒）：添加时间（访达 Date Added 优先，回退创建时间）、创建时间（birthtime）、修改时间（mtime）。
#[derive(Debug, Clone, Copy)]
pub struct FileDates {
    pub date_added: i64,
    pub created_at: i64,
    pub modified_at: i64,
}

pub fn file_dates(path: &Path, md: &std::fs::Metadata) -> FileDates {
    let to_secs = |t: std::time::SystemTime| t.duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let created_at = md.created().map(to_secs).unwrap_or(0);
    let modified_at = md.modified().map(to_secs).unwrap_or(0);
    let xattr_added = macos_date_added_xattr(path).filter(|&v| v > 0);
    let date_added = xattr_added.unwrap_or(if created_at > 0 { created_at } else { modified_at });
    FileDates { date_added, created_at, modified_at }
}

/// 读取 macOS 访达「添加日期」扩展属性 `com.apple.metadata:kMDItemDateAdded`（二进制 plist 中的 CFDate）。
/// CFDate 存的是自 2001-01-01 UTC 起的秒数，需要加 978307200 转成 Unix 时间戳。
fn macos_date_added_xattr(path: &Path) -> Option<i64> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        let name = b"com.apple.metadata:kMDItemDateAdded\0";
        unsafe {
            let size = libc::getxattr(c_path.as_ptr(), name.as_ptr() as *const std::os::raw::c_char, std::ptr::null_mut(), 0, 0, 0);
            if size <= 16 {
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            let got = libc::getxattr(c_path.as_ptr(), name.as_ptr() as *const std::os::raw::c_char, buf.as_mut_ptr() as *mut std::ffi::c_void, buf.len(), 0, 0);
            if got <= 0 || &buf[..8.min(buf.len())] != b"bplist00" {
                return None;
            }
            // 二进制 plist 对象表在头部 bplist00 之后：单元素数组后紧跟 0x33 标记的 8 字节大端 CFDate
            let end = buf.len().saturating_sub(9).min(64);
            for i in 8..end {
                if buf[i] == 0x33 {
                    let secs = f64::from_be_bytes(buf[i + 1..i + 9].try_into().ok()?);
                    if secs.is_finite() && secs > 0.0 {
                        return Some((secs + 978_307_200.0) as i64);
                    }
                }
            }
            None
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        None
    }
}

/// 确保已添加音乐文件夹；若已存在或在父子嵌套范围内返回对应错误。
pub fn add_folder(conn: &Connection, path: &Path) -> Result<i64, String> {
    let path_s = path.to_string_lossy().to_string();
    let existing: Vec<String> = conn
        .prepare("SELECT path FROM folders")
        .map_err(|e| e.to_string())?
        .query_map([], |r| r.get(0))
        .map_err(|e| e.to_string())?
        .filter_map(|r| r.ok())
        .collect();
    for e in &existing {
        if path_s == *e || path_s.starts_with(&format!("{e}/")) || e.starts_with(&format!("{path_s}/")) {
            return Err(crate::i18n::tr_fmt(crate::i18n::Key::ErrFolderAlreadyWatched, &[("path", &e)]));
        }
    }
    conn.execute(
        "INSERT INTO folders(path, added_at) VALUES (?1, ?2)",
        params![path_s, now_secs()],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

/// 移除音乐文件夹（级联删除曲目与播放列表引用）。
pub fn remove_folder(conn: &Connection, folder_id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM folders WHERE id = ?1", params![folder_id])?;
    Ok(())
}

/// 列出所有音乐文件夹：`(id, path)`。
pub fn list_folders(conn: &Connection) -> Vec<(i64, String)> {
    conn.prepare("SELECT id, path FROM folders ORDER BY id")
        .and_then(|mut s| {
            s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<_>, _>>()
        })
        .unwrap_or_default()
}

/// 对账一批文件：在单个事务里检查 size+mtime，把新增/变化/曾缺失的文件解析 upsert 入库。
/// 返回实际写入（或恢复缺失标记）的曲目数。供索引线程按 50 首一批渐进扫描。
pub fn upsert_audio_files(conn: &Connection, folder_id: i64, files: &[PathBuf]) -> rusqlite::Result<usize> {
    let tx = conn.unchecked_transaction()?;
    let mut changed = 0usize;
    for path in files {
        if let Some(p) = reconcile_one(&tx, folder_id, path)? {
            changed += p;
        }
    }
    tx.commit()?;
    Ok(changed)
}

/// 处理单个文件的入库/恢复；返回 `Some(1)` 表示有写入，`Some(0)` 表示未变化。须在事务内调用。
fn reconcile_one(tx: &rusqlite::Transaction<'_>, folder_id: i64, path: &Path) -> rusqlite::Result<Option<usize>> {
    let path_s = path.to_string_lossy().to_string();
    let Ok(md) = std::fs::metadata(path) else { return Ok(Some(0)) };
    let size = md.len() as i64;
    let mtime_ns = md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos() as i64).unwrap_or(0);
    let row: Option<(i64, i64, i64)> = tx
        .query_row("SELECT id, size, mtime_ns FROM tracks WHERE path = ?1", params![path_s], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    if let Some((_id, s, m)) = row {
        if s == size && m == mtime_ns {
            let n = tx.execute("UPDATE tracks SET missing = 0 WHERE path = ?1 AND missing = 1", params![path_s])?;
            return Ok(Some(if n > 0 { 1 } else { 0 }));
        }
    }
    if let Some(meta) = parse_track_meta(path) {
        upsert_track(tx, folder_id, path, size, mtime_ns, file_dates(path, &md), &meta)?;
        return Ok(Some(1));
    }
    Ok(Some(0))
}

/// 对账一个目录（递归含子目录）：磁盘上新增/修改的解析入库，消失的置 `missing=1`，整体在一个事务里提交。
/// 返回是否有任何变化。
pub fn reconcile_dir(conn: &Connection, folder_id: i64, dir: &Path) -> rusqlite::Result<bool> {
    let tx = conn.unchecked_transaction()?;
    let on_disk = list_audio_files_recursive(dir);
    let mut seen: Vec<String> = Vec::with_capacity(on_disk.len());
    let mut changed = false;
    for path in &on_disk {
        seen.push(path.to_string_lossy().to_string());
        if reconcile_one(&tx, folder_id, path)?.unwrap_or(0) > 0 {
            changed = true;
        }
    }
    changed |= mark_dir_missing(&tx, dir, &seen)? > 0;
    tx.commit()?;
    Ok(changed)
}

/// 把目录（含其子目录）下数据库有、磁盘已不存在的曲目置为 `missing=1`。
fn mark_dir_missing(conn: &Connection, dir: &Path, seen_paths: &[String]) -> rusqlite::Result<usize> {
    let dir_s = dir.to_string_lossy().to_string();
    let prefix = format!("{dir_s}/%");
    let existing: Vec<String> = conn
        .prepare("SELECT path FROM tracks WHERE (dir = ?1 OR dir LIKE ?2) AND missing = 0")?
        .query_map(params![dir_s, prefix], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut n = 0usize;
    for p in existing {
        if !seen_paths.contains(&p) && !Path::new(&p).exists() {
            conn.execute("UPDATE tracks SET missing = 1 WHERE path = ?1", params![p])?;
            n += 1;
        }
    }
    Ok(n)
}

fn upsert_track(
    conn: &Connection,
    folder_id: i64,
    path: &Path,
    size: i64,
    mtime_ns: i64,
    dates: FileDates,
    m: &TrackMeta,
) -> rusqlite::Result<()> {
    let path_s = path.to_string_lossy().to_string();
    let dir_s = path.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let file_name = path.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
    let ext = path.extension().and_then(|x| x.to_str()).map(|x| x.to_ascii_lowercase()).unwrap_or_default();
    let now = now_secs();
    conn.execute(
        "INSERT INTO tracks(folder_id, path, dir, file_name, ext, size, mtime_ns,
            title, artist, album, album_artist, genre, year, track_no, disc_no,
            duration_ms, bitrate_kbps, sample_rate, has_embedded_cover, has_embedded_lyrics,
            missing, added_at, updated_at, date_added, created_at, modified_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, 0, ?21, ?21, ?22, ?23, ?24)
         ON CONFLICT(path) DO UPDATE SET
            folder_id = excluded.folder_id, dir = excluded.dir, file_name = excluded.file_name, ext = excluded.ext,
            size = excluded.size, mtime_ns = excluded.mtime_ns,
            title = excluded.title, artist = excluded.artist, album = excluded.album, album_artist = excluded.album_artist,
            genre = excluded.genre, year = excluded.year, track_no = excluded.track_no, disc_no = excluded.disc_no,
            duration_ms = excluded.duration_ms, bitrate_kbps = excluded.bitrate_kbps, sample_rate = excluded.sample_rate,
            has_embedded_cover = excluded.has_embedded_cover, has_embedded_lyrics = excluded.has_embedded_lyrics,
            missing = 0, updated_at = excluded.updated_at,
            date_added = CASE WHEN tracks.date_added > 0 THEN tracks.date_added ELSE excluded.date_added END,
            created_at = excluded.created_at, modified_at = excluded.modified_at",
        params![
            folder_id, path_s, dir_s, file_name, ext, size, mtime_ns,
            m.title, m.artist, m.album, m.album_artist, m.genre, m.year, m.track_no, m.disc_no,
            m.duration_ms, m.bitrate_kbps, m.sample_rate, m.has_embedded_cover as i64, m.has_embedded_lyrics as i64,
            now, dates.date_added, dates.created_at, dates.modified_at
        ],
    )?;
    Ok(())
}

/// 列出音乐文件夹下全部非隐藏音频文件路径（只读文件名、不解析标签，毫秒级完成）。
pub fn list_audio_files_recursive(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk_audio_paths(root, &mut out);
    out.sort();
    out
}

fn walk_audio_paths(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        if e.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(ft) = e.file_type() else { continue };
        let path = e.path();
        if ft.is_dir() {
            walk_audio_paths(&path, out);
        } else if ft.is_file() {
            let ext = path.extension().and_then(|x| x.to_str()).map(|x| x.to_ascii_lowercase());
            if ext.as_deref().is_some_and(|x| AUDIO_EXTS.contains(&x)) {
                out.push(path);
            }
        }
    }
}

/// 全量扫描一个文件夹（同步版本，主要供离线工具与测试；索引进程内用分批 `upsert_audio_files`）。
pub fn scan_folder(conn: &Connection, folder_id: i64, root: &Path) -> rusqlite::Result<usize> {
    let files = list_audio_files_recursive(root);
    let mut changed = 0usize;
    for chunk in files.chunks(50) {
        changed += upsert_audio_files(conn, folder_id, chunk)?;
    }
    changed += mark_missing_in_folder(conn, folder_id)?;
    Ok(changed)
}

/// 把一个文件夹里磁盘上已经不存在的曲目全部置为 `missing = 1`，返回变化的曲目数。
pub fn mark_missing_in_folder(conn: &Connection, folder_id: i64) -> rusqlite::Result<usize> {
    let tx = conn.unchecked_transaction()?;
    let existing: Vec<(i64, String)> = {
        let mut stmt = tx.prepare("SELECT id, path FROM tracks WHERE folder_id = ?1 AND missing = 0")?;
        stmt.query_map(params![folder_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<_>, _>>()?
    };
    let mut n = 0usize;
    for (id, p) in existing {
        if !Path::new(&p).exists() {
            tx.execute("UPDATE tracks SET missing = 1 WHERE id = ?1", params![id])?;
            n += 1;
        }
    }
    tx.commit()?;
    Ok(n)
}

// ---------------------------------------------------------------- 曲目查询

fn row_to_track(r: &rusqlite::Row<'_>) -> rusqlite::Result<Track> {
    Ok(Track {
        id: r.get(0)?,
        path: r.get(1)?,
        dir: r.get(2)?,
        file_name: r.get(3)?,
        ext: r.get(4)?,
        title: r.get(5)?,
        artist: r.get(6)?,
        album: r.get(7)?,
        album_artist: r.get(8)?,
        genre: r.get(9)?,
        year: r.get(10)?,
        track_no: r.get(11)?,
        disc_no: r.get(12)?,
        duration_ms: r.get(13)?,
        bitrate_kbps: r.get(14)?,
        sample_rate: r.get(15)?,
        has_embedded_cover: r.get::<_, i64>(16)? != 0,
        has_embedded_lyrics: r.get::<_, i64>(17)? != 0,
        missing: r.get::<_, i64>(18)? != 0,
        added_at: r.get(19)?,
        updated_at: r.get(23)?,
        date_added: r.get(24)?,
        created_at: r.get(25)?,
        modified_at: r.get(26)?,
        play_count: r.get(20)?,
        skip_count: r.get(21)?,
        last_played_at: r.get(22)?,
    })
}

const TRACK_COLS: &str = "id, path, dir, file_name, ext, title, artist, album, album_artist, genre, year, track_no, disc_no, duration_ms, bitrate_kbps, sample_rate, has_embedded_cover, has_embedded_lyrics, missing, added_at, play_count, skip_count, last_played_at, updated_at, date_added, created_at, modified_at";

/// 带 `t.` 前缀的列清单，用于 `tracks t` 联表查询避免列名歧义。
const TRACK_COLS_T: &str = "t.id, t.path, t.dir, t.file_name, t.ext, t.title, t.artist, t.album, t.album_artist, t.genre, t.year, t.track_no, t.disc_no, t.duration_ms, t.bitrate_kbps, t.sample_rate, t.has_embedded_cover, t.has_embedded_lyrics, t.missing, t.added_at, t.play_count, t.skip_count, t.last_played_at, t.updated_at, t.date_added, t.created_at, t.modified_at";

pub fn get_track(conn: &Connection, id: i64) -> Option<Track> {
    conn.query_row(&format!("SELECT {TRACK_COLS} FROM tracks WHERE id = ?1"), params![id], row_to_track).optional().ok().flatten()
}

/// 某文件夹下的全部曲目（含缺失），按路径排序。
pub fn tracks_in_folder(conn: &Connection, folder_id: i64) -> Vec<Track> {
    conn.prepare(&format!("SELECT {TRACK_COLS} FROM tracks WHERE folder_id = ?1 ORDER BY path"))
        .and_then(|mut s| s.query_map(params![folder_id], row_to_track)?.collect::<Result<Vec<_>, _>>())
        .unwrap_or_default()
}

/// 曲目在列表中的显示名：标题，缺失时用文件名。
pub fn display_title(t: &Track) -> String {
    t.title.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| t.file_name.clone())
}

// ---------------------------------------------------------------- 播放列表

pub fn list_playlists(conn: &Connection) -> Vec<Playlist> {
    conn.prepare("SELECT id, name, kind, position FROM playlists ORDER BY position, id")
        .and_then(|mut s| {
            s.query_map([], |r| {
                Ok(Playlist {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    kind: PlaylistKind::from_str(&r.get::<_, String>(2)?),
                    position: r.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()
        })
        .unwrap_or_default()
}

pub fn create_playlist(conn: &Connection, name: &str, kind: PlaylistKind) -> rusqlite::Result<i64> {
    // 内置媒体库歌单由程序合成，不能写进数据库
    if kind == PlaylistKind::Library {
        return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(std::io::ErrorKind::InvalidInput, crate::i18n::tr(crate::i18n::Key::ErrBuiltinLibraryReadOnly)))));
    }
    let now = now_secs();
    let pos: i64 = conn.query_row("SELECT COALESCE(MAX(position), -1) + 1 FROM playlists", [], |r| r.get(0))?;
    conn.execute(
        "INSERT INTO playlists(name, kind, position, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
        params![name, kind.as_str(), pos, now],
    )?;
    let id = conn.last_insert_rowid();
    if kind == PlaylistKind::Smart {
        conn.execute(
            "INSERT INTO smart_rules(playlist_id, rules_json) VALUES (?1, ?2)",
            params![id, default_rule_json()],
        )?;
    }
    Ok(id)
}

pub fn rename_playlist(conn: &Connection, id: i64, name: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE playlists SET name = ?2, updated_at = ?3 WHERE id = ?1", params![id, name, now_secs()])?;
    Ok(())
}

pub fn delete_playlist(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM playlists WHERE id = ?1", params![id])?;
    Ok(())
}

/// 按给定顺序重排播放列表的 `position`。
pub fn reorder_playlists(conn: &Connection, ids_in_order: &[i64]) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    for (i, id) in ids_in_order.iter().enumerate() {
        tx.execute("UPDATE playlists SET position = ?2 WHERE id = ?1", params![id, i as i64])?;
    }
    tx.commit()
}

/// 普通播放列表里的曲目 id（按位置）。
pub fn playlist_track_ids(conn: &Connection, playlist_id: i64) -> Vec<i64> {
    conn.prepare("SELECT track_id FROM playlist_items WHERE playlist_id = ?1 ORDER BY position")
        .and_then(|mut s| s.query_map(params![playlist_id], |r| r.get(0))?.collect::<Result<Vec<i64>, _>>())
        .unwrap_or_default()
}

/// 普通播放列表的曲目（含缺失条目）。单条 JOIN 查询按 `position` 排序，避免 N+1 次逐行查询。
pub fn playlist_tracks(conn: &Connection, playlist_id: i64) -> Vec<Track> {
    conn.prepare(&format!(
        "SELECT {TRACK_COLS_T} FROM tracks t JOIN playlist_items pi ON pi.track_id = t.id WHERE pi.playlist_id = ?1 ORDER BY pi.position"
    ))
    .and_then(|mut s| s.query_map(params![playlist_id], row_to_track)?.collect::<Result<Vec<_>, _>>())
    .unwrap_or_default()
}

/// 内置媒体库歌单的曲目：索引库中全部曲目（含缺失），按标题与 id 稳定排序。
pub fn all_tracks(conn: &Connection) -> Vec<Track> {
    conn.prepare(&format!("SELECT {TRACK_COLS} FROM tracks ORDER BY title, id"))
        .and_then(|mut s| s.query_map([], row_to_track)?.collect::<Result<Vec<_>, _>>())
        .unwrap_or_default()
}

pub fn playlist_add_tracks(conn: &Connection, playlist_id: i64, track_ids: &[i64]) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    let mut pos: i64 = tx.query_row(
        "SELECT COALESCE(MAX(position), -1) + 1 FROM playlist_items WHERE playlist_id = ?1",
        params![playlist_id],
        |r| r.get(0),
    )?;
    for tid in track_ids {
        tx.execute("INSERT INTO playlist_items(playlist_id, position, track_id) VALUES (?1, ?2, ?3)", params![playlist_id, pos, tid])?;
        pos += 1;
    }
    tx.commit()
}

/// 移除播放列表中某位置的条目（并重排后续位置）。
pub fn playlist_remove_at(conn: &Connection, playlist_id: i64, index: usize) -> rusqlite::Result<()> {
    let ids = playlist_track_ids(conn, playlist_id);
    if index >= ids.len() {
        return Ok(());
    }
    let mut remaining = ids;
    remaining.remove(index);
    set_playlist_items(conn, playlist_id, &remaining)
}

fn set_playlist_items(conn: &Connection, playlist_id: i64, track_ids: &[i64]) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM playlist_items WHERE playlist_id = ?1", params![playlist_id])?;
    for (i, tid) in track_ids.iter().enumerate() {
        tx.execute(
            "INSERT INTO playlist_items(playlist_id, position, track_id) VALUES (?1, ?2, ?3)",
            params![playlist_id, i as i64, tid],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// 把 `from` 位置的条目移动到 `to` 位置。
pub fn playlist_move(conn: &Connection, playlist_id: i64, from: usize, to: usize) -> rusqlite::Result<()> {
    let mut ids = playlist_track_ids(conn, playlist_id);
    if from >= ids.len() || to >= ids.len() || from == to {
        return Ok(());
    }
    let item = ids.remove(from);
    ids.insert(to, item);
    set_playlist_items(conn, playlist_id, &ids)
}

/// 列表显示用的轻量曲目行：只取表格列需要的字段，避免每次刷新把整行 24 列都搬进内存。
#[derive(Debug, Clone, PartialEq)]
pub struct TrackSummary {
    pub id: i64,
    pub path: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub track_no: Option<i64>,
    pub duration_ms: i64,
    pub bitrate_kbps: Option<i64>,
    pub sample_rate: Option<i64>,
    pub missing: bool,
    pub play_count: i64,
    pub added_at: i64,
    pub date_added: i64,
    pub created_at: i64,
    pub modified_at: i64,
    pub last_played_at: Option<i64>,
    pub updated_at: i64,
    /// 预计算的静态显示文本，避免列表每帧对可见行重复 String 分配与格式化。
    pub title_text: std::sync::Arc<str>,
    pub artist_text: std::sync::Arc<str>,
    pub album_text: std::sync::Arc<str>,
    pub genre_text: std::sync::Arc<str>,
    pub bitrate_text: String,
    pub duration_text: String,
}

const SUMMARY_COLS_T: &str = "t.id, t.path, t.title, t.artist, t.album, t.genre, t.year, t.track_no, t.duration_ms, t.bitrate_kbps, t.sample_rate, t.missing, t.play_count, t.added_at, t.last_played_at, t.updated_at, COALESCE(NULLIF(t.date_added, 0), t.created_at, t.added_at) AS fs_added, COALESCE(t.created_at, 0) AS fs_created, COALESCE(t.modified_at, 0) AS fs_modified";

fn row_to_summary(r: &rusqlite::Row<'_>) -> rusqlite::Result<TrackSummary> {
    let path: String = r.get(1)?;
    let title: Option<String> = r.get(2)?;
    let duration_ms: i64 = r.get(8)?;
    let bitrate_kbps: Option<i64> = r.get(9)?;
    let title_text: std::sync::Arc<str> = title.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| {
        Path::new(&path).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| path.clone())
    }).into();
    let secs = (duration_ms.max(0) / 1000) as u64;
    Ok(TrackSummary {
        id: r.get(0)?,
        path,
        artist_text: r.get::<_, Option<String>>(3)?.unwrap_or_default().into(),
        album_text: r.get::<_, Option<String>>(4)?.unwrap_or_default().into(),
        genre_text: r.get::<_, Option<String>>(5)?.unwrap_or_default().into(),
        artist: None,
        album: None,
        genre: None,
        title,
        year: r.get(6)?,
        track_no: r.get(7)?,
        duration_ms,
        bitrate_kbps,
        sample_rate: r.get(10)?,
        missing: r.get::<_, i64>(11)? != 0,
        play_count: r.get(12)?,
        added_at: r.get(13)?,
        date_added: r.get(16)?,
        created_at: r.get(17)?,
        modified_at: r.get(18)?,
        last_played_at: r.get(14)?,
        updated_at: r.get(15)?,
        title_text,
        bitrate_text: bitrate_kbps.filter(|b| *b > 0).map(|b| format!("{b}K")).unwrap_or_default(),
        duration_text: format!("{:02}:{:02}", secs / 60, secs % 60),
    })
}

pub fn summary_display_title(t: &TrackSummary) -> String {
    t.title.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| {
        Path::new(&t.path).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| t.path.clone())
    })
}

fn track_order_sql(p: &Playlist, sort: Option<crate::ports::TrackSort>) -> String {
    if let Some(s) = sort.filter(|s| s.column.sortable()) {
        let dir = if s.descending { "DESC" } else { "ASC" };
        return format!(" ORDER BY {} COLLATE NOCASE {} , t.id ASC", s.column.sort_sql_column(), dir);
    }
    match p.kind {
        PlaylistKind::Library => " ORDER BY t.title COLLATE NOCASE, t.id".into(),
        PlaylistKind::Normal => " ORDER BY pi.position".into(),
        PlaylistKind::Smart => String::new(),
    }
}

/// 列表用的轻量行查询：内置媒体库、普通列表、智能列表统一入口；`sort` 覆盖默认顺序。
pub fn track_summaries_for(conn: &Connection, p: &Playlist, now_secs: i64, sort: Option<crate::ports::TrackSort>) -> Vec<TrackSummary> {
    match p.kind {
        PlaylistKind::Library | PlaylistKind::Normal => {
            let from = if p.kind == PlaylistKind::Library {
                format!("SELECT {SUMMARY_COLS_T} FROM tracks t")
            } else {
                format!("SELECT {SUMMARY_COLS_T} FROM tracks t JOIN playlist_items pi ON pi.track_id = t.id WHERE pi.playlist_id = {}", p.id)
            };
            let sql = format!("{from}{}", track_order_sql(p, sort));
            conn.prepare(&sql)
                .and_then(|mut s| s.query_map([], row_to_summary)?.collect::<Result<Vec<_>, _>>())
                .unwrap_or_default()
        }
        PlaylistKind::Smart => smart_summary_rows(conn, p, now_secs, sort),
    }
}

fn smart_summary_rows(conn: &Connection, p: &Playlist, now_secs: i64, sort: Option<crate::ports::TrackSort>) -> Vec<TrackSummary> {
    let Some(rule) = load_rule(conn, p.id) else { return Vec::new() };
    if rule.conditions.is_empty() {
        return Vec::new();
    }
    let (where_sql, args) = compile_where(&rule, now_secs);
    if where_sql.is_empty() {
        return Vec::new();
    }
    let order_by = if let Some(s) = sort.filter(|s| s.column.sortable()) {
        let dir = if s.descending { "DESC" } else { "ASC" };
        format!("{} COLLATE NOCASE {dir}, id ASC", s.column.sort_sql_column())
    } else {
        let dir = match rule.sort.direction {
            Direction::Asc => "ASC",
            Direction::Desc => "DESC",
        };
        format!("{} COLLATE NOCASE {dir}, id ASC", rule.sort.field.sort_sql_column())
    };
    let limit_sql = match rule.limit {
        Some(n) if n > 0 => format!(" LIMIT {n}"),
        _ => String::new(),
    };
    let cols: String = SUMMARY_COLS_T.split(", ").map(|c| c.replace("t.", "")).collect::<Vec<_>>().join(", ");
    let sql = format!("SELECT {cols} FROM tracks t WHERE missing = 0 AND {where_sql} ORDER BY {order_by}{limit_sql}");
    let params: Vec<&dyn rusqlite::ToSql> = args.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
    // 注意 row_to_summary 读取的是位置下标，顺序与 SUMMARY_COLS_T 一致
    conn.prepare(&sql)
        .and_then(|mut s| s.query_map(params.as_slice(), row_to_summary)?.collect::<Result<Vec<_>, _>>())
        .unwrap_or_default()
}

/// 播放列表的全部曲目 id（只查 id，双击播放组队列快照时不用加载整行字符串）。
pub fn playlist_track_ids_for(conn: &Connection, p: &Playlist, sort: Option<crate::ports::TrackSort>) -> Vec<i64> {
    match p.kind {
        PlaylistKind::Library | PlaylistKind::Normal => {
            let from = if p.kind == PlaylistKind::Library {
                "SELECT t.id FROM tracks t".to_string()
            } else {
                format!("SELECT t.id FROM tracks t JOIN playlist_items pi ON pi.track_id = t.id WHERE pi.playlist_id = {}", p.id)
            };
            let sql = format!("{from}{}", track_order_sql(p, sort));
            conn.prepare(&sql)
                .and_then(|mut s| s.query_map([], |r| r.get::<_, i64>(0))?.collect::<Result<Vec<_>, _>>())
                .unwrap_or_default()
        }
        PlaylistKind::Smart => {
            let Some(rule) = load_rule(conn, p.id) else { return Vec::new() };
            if rule.conditions.is_empty() {
                return Vec::new();
            }
            let (where_sql, args) = compile_where(&rule, now_secs());
            if where_sql.is_empty() {
                return Vec::new();
            }
            let order_by = if let Some(s) = sort.filter(|s| s.column.sortable()) {
                let dir = if s.descending { "DESC" } else { "ASC" };
                format!("{} COLLATE NOCASE {dir}, id ASC", s.column.sort_sql_column())
            } else {
                let dir = match rule.sort.direction {
                    Direction::Asc => "ASC",
                    Direction::Desc => "DESC",
                };
                format!("{} COLLATE NOCASE {dir}, id ASC", rule.sort.field.sort_sql_column())
            };
            let limit_sql = match rule.limit {
                Some(n) if n > 0 => format!(" LIMIT {n}"),
                _ => String::new(),
            };
            let sql = format!("SELECT id FROM tracks WHERE missing = 0 AND {where_sql} ORDER BY {order_by}{limit_sql}");
            let params: Vec<&dyn rusqlite::ToSql> = args.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
            conn.prepare(&sql)
                .and_then(|mut s| s.query_map(params.as_slice(), |r| r.get::<_, i64>(0))?.collect::<Result<Vec<_>, _>>())
                .unwrap_or_default()
        }
    }
}

/// 全库搜索（用于查重与临时点歌）：按空格分词做 AND，每个词在标题、艺术家、专辑、文件名中任一命中即可。
/// 默认按标题排；传入 `sort` 时按指定列排序。普通歌单 `ui_settings.sort` 可能是用户手动顺序（None），搜索统一退回标题序。
pub fn search_tracks(conn: &Connection, query: &str, sort: Option<crate::ports::TrackSort>) -> Vec<TrackSummary> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|w| format!("%{}%", escape_like(w)))
        .collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let mut clauses = Vec::new();
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    for pattern in &terms {
        let idx = params.len() + 1;
        clauses.push(format!(
            "(t.title LIKE ?{idx} ESCAPE '\\' OR t.artist LIKE ?{idx} ESCAPE '\\' OR t.album LIKE ?{idx} ESCAPE '\\' OR t.file_name LIKE ?{idx} ESCAPE '\\')"
        ));
        params.push(Box::new(pattern.clone()));
    }
    let where_sql = format!("t.missing = 0 AND ({})", clauses.join(" AND "));
    let order_sql = if let Some(s) = sort.filter(|s| s.column.sortable()) {
        let dir = if s.descending { "DESC" } else { "ASC" };
        format!(" ORDER BY {} COLLATE NOCASE {dir}, t.id ASC", s.column.sort_sql_column())
    } else {
        " ORDER BY COALESCE(NULLIF(t.title, ''), t.file_name) COLLATE NOCASE, t.id ASC".to_string()
    };
    let sql = format!("SELECT {SUMMARY_COLS_T} FROM tracks t WHERE {where_sql}{order_sql}");
    let refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    conn.prepare(&sql)
        .and_then(|mut st| st.query_map(refs.as_slice(), row_to_summary)?.collect::<Result<Vec<_>, _>>())
        .unwrap_or_default()
}

/// 重命名文件后原地更新原曲目行（保留 `id`、`playlist_items`、`play_count`、`added_at`），随后重解析新路径。
pub fn relocate_track(conn: &Connection, track_id: i64, new_path: &Path) -> rusqlite::Result<()> {
    let new_s = new_path.to_string_lossy().to_string();
    let dir_s = new_path.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let name_s = new_path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let ext = new_path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE tracks SET path = ?1, dir = ?2, file_name = ?3, ext = ?4 WHERE id = ?5",
        params![new_s, dir_s, name_s, ext, track_id],
    )?;
    if let Some(folder_id) = tx.query_row::<i64, _, _>("SELECT folder_id FROM tracks WHERE id = ?1", params![track_id], |r| r.get(0)).optional()? {
        if let Some(meta) = parse_track_meta(new_path) {
            let md = std::fs::metadata(new_path).ok();
            let size = md.as_ref().map(|m| m.len() as i64).unwrap_or(0);
            let mtime_ns = md.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos() as i64).unwrap_or(0);
            let fallback_dates = FileDates { date_added: 0, created_at: 0, modified_at: 0 };
            let dates = md.as_ref().map(|m| file_dates(new_path, m)).unwrap_or(fallback_dates);
            upsert_track(&tx, folder_id, new_path, size, mtime_ns, dates, &meta)?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// 外部删除/移入废纸篓后，把曲目置为缺失（普通列表保留记录提示缺失，监听对账也会走到这里）。
pub fn mark_track_missing(conn: &Connection, track_id: i64) -> rusqlite::Result<()> {
    conn.execute("UPDATE tracks SET missing = 1, updated_at = ?1 WHERE id = ?2", params![now_secs(), track_id])?;
    Ok(())
}

/// 每个音乐文件夹的曲目数 `(folder_id, count)`（一条分组查询搞定，不逐文件夹 COUNT）。
pub fn folder_counts(conn: &Connection) -> Vec<(i64, usize)> {
    let mut counts: Vec<(i64, usize)> = conn
        .prepare("SELECT folder_id, COUNT(*) FROM tracks GROUP BY folder_id")
        .and_then(|mut s| s.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as usize)))?.collect::<Result<Vec<_>, _>>())
        .unwrap_or_default();
    for (id, _) in list_folders(conn) {
        if !counts.iter().any(|(cid, _)| *cid == id) {
            counts.push((id, 0));
        }
    }
    counts
}

/// 左栏显示的曲目数：内置媒体库统计索引总数；智能列表用 SQL `COUNT(*)` 而不是把整表查出来数。
pub fn playlist_count(conn: &Connection, p: &Playlist) -> usize {
    match p.kind {
        PlaylistKind::Library => {
            conn.query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get::<_, i64>(0)).unwrap_or(0) as usize
        }
        PlaylistKind::Normal => {
            conn.query_row("SELECT COUNT(*) FROM playlist_items WHERE playlist_id = ?1", params![p.id], |r| r.get::<_, i64>(0)).unwrap_or(0) as usize
        }
        PlaylistKind::Smart => {
            let Some(rule) = load_rule(conn, p.id) else { return 0 };
            if rule.conditions.is_empty() {
                return 0;
            }
            let (where_sql, args) = compile_where(&rule, now_secs());
            if where_sql.is_empty() {
                return 0;
            }
            let sql = format!("SELECT COUNT(*) FROM tracks WHERE missing = 0 AND {where_sql}");
            let params: Vec<&dyn rusqlite::ToSql> = args.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
            conn.query_row(&sql, params.as_slice(), |r| r.get::<_, i64>(0)).unwrap_or(0) as usize
        }
    }
}

// ---------------------------------------------------------------- 智能播放列表

/// 组合逻辑。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MatchLogic {
    #[default]
    All,
    Any,
}

/// 智能播放列表可用字段。`Folder` 指曲目所在目录 `dir` 的路径前缀，不是左栏注册的「音乐文件夹」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Title,
    Artist,
    Album,
    AlbumArtist,
    Genre,
    Year,
    DurationMs,
    BitrateKbps,
    SampleRate,
    TrackNo,
    Folder,
    AddedAt,
    PlayCount,
    LastPlayedAt,
    SkipCount,
}

impl Field {
    pub const ALL: [Field; 15] = [
        Field::Title, Field::Artist, Field::Album, Field::AlbumArtist, Field::Genre, Field::Year,
        Field::DurationMs, Field::BitrateKbps, Field::SampleRate, Field::TrackNo, Field::Folder,
        Field::AddedAt, Field::PlayCount, Field::LastPlayedAt, Field::SkipCount,
    ];

    pub fn label(self) -> &'static str {
        use crate::i18n::{Key, tr};
        match self {
            Field::Title => tr(Key::FieldTitle),
            Field::Artist => tr(Key::FieldArtist),
            Field::Album => tr(Key::FieldAlbum),
            Field::AlbumArtist => tr(Key::FieldAlbumArtist),
            Field::Genre => tr(Key::FieldGenre),
            Field::Year => tr(Key::FieldYear),
            Field::DurationMs => tr(Key::FieldDurationMs),
            Field::BitrateKbps => tr(Key::FieldBitrateKbps),
            Field::SampleRate => tr(Key::FieldSampleRate),
            Field::TrackNo => tr(Key::FieldTrackNo),
            Field::Folder => tr(Key::FieldFolder),
            Field::AddedAt => tr(Key::FieldAddedAt),
            Field::PlayCount => tr(Key::FieldPlayCount),
            Field::LastPlayedAt => tr(Key::FieldLastPlayedAt),
            Field::SkipCount => tr(Key::FieldSkipCount),
        }
    }

    pub fn column(self) -> &'static str {
        match self {
            Field::Title => "title",
            Field::Artist => "artist",
            Field::Album => "album",
            Field::AlbumArtist => "album_artist",
            Field::Genre => "genre",
            Field::Year => "year",
            Field::DurationMs => "duration_ms",
            Field::BitrateKbps => "bitrate_kbps",
            Field::SampleRate => "sample_rate",
            Field::TrackNo => "track_no",
            Field::Folder => "dir",
            Field::AddedAt => "added_at",
            Field::PlayCount => "play_count",
            Field::LastPlayedAt => "last_played_at",
            Field::SkipCount => "skip_count",
        }
    }

    pub fn is_text(self) -> bool {
        matches!(self, Field::Title | Field::Artist | Field::Album | Field::AlbumArtist | Field::Genre | Field::Folder)
    }

    pub fn is_time(self) -> bool {
        matches!(self, Field::AddedAt | Field::LastPlayedAt)
    }

    /// 该字段允许的操作符（按界面顺序）。
    pub fn ops(self) -> Vec<Op> {
        if self.is_text() {
            vec![Op::Equals, Op::Contains, Op::NotContains]
        } else if self.is_time() {
            vec![Op::WithinDays, Op::BeforeDaysAgo, Op::IsEmpty, Op::IsNotEmpty]
        } else {
            vec![Op::Equals, Op::Greater, Op::Less, Op::InRange, Op::IsEmpty, Op::IsNotEmpty]
        }
    }

    pub fn default_op(self) -> Op {
        if self.is_text() {
            Op::Contains
        } else if self.is_time() {
            Op::WithinDays
        } else {
            Op::Equals
        }
    }
}

/// 条件操作符。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Equals,
    Contains,
    NotContains,
    Greater,
    Less,
    InRange,
    IsEmpty,
    IsNotEmpty,
    WithinDays,
    BeforeDaysAgo,
}

impl Op {
    pub fn label(self) -> &'static str {
        use crate::i18n::{Key, tr};
        match self {
            Op::Equals => tr(Key::OpEquals),
            Op::Contains => tr(Key::OpContains),
            Op::NotContains => tr(Key::OpNotContains),
            Op::Greater => tr(Key::OpGreater),
            Op::Less => tr(Key::OpLess),
            Op::InRange => tr(Key::OpInRange),
            Op::IsEmpty => tr(Key::OpIsEmpty),
            Op::IsNotEmpty => tr(Key::OpIsNotEmpty),
            Op::WithinDays => tr(Key::OpWithinDays),
            Op::BeforeDaysAgo => tr(Key::OpBeforeDaysAgo),
        }
    }
}

/// 一条条件。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    pub field: Field,
    pub op: Op,
    #[serde(default)]
    pub value: serde_json::Value,
}

/// 排序方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Asc,
    #[default]
    Desc,
}

/// 排序设置：使用曲目列表的列（排除封面、状态），与表头排序共用同一套列定义。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sort {
    pub field: crate::ports::ColumnId,
    pub direction: Direction,
}

/// 一条智能播放列表规则。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub version: u32,
    #[serde(rename = "match")]
    pub match_logic: MatchLogic,
    pub conditions: Vec<Condition>,
    pub sort: Sort,
    pub limit: Option<u32>,
}

impl Default for Rule {
    fn default() -> Rule {
        Rule {
            version: 1,
            match_logic: MatchLogic::All,
            conditions: vec![Condition {
                field: Field::Title,
                op: Op::Contains,
                value: serde_json::Value::String(String::new()),
            }],
            sort: Sort { field: crate::ports::ColumnId::AddedAt, direction: Direction::Desc },
            limit: None,
        }
    }
}

pub fn default_rule_json() -> String {
    serde_json::to_string(&Rule::default()).unwrap_or_else(|_| "{}".into())
}

/// 读取规则；缺失或反序列化失败时返回 `None`。
pub fn load_rule(conn: &Connection, playlist_id: i64) -> Option<Rule> {
    let json: String = conn
        .query_row("SELECT rules_json FROM smart_rules WHERE playlist_id = ?1", params![playlist_id], |r| r.get(0))
        .optional()
        .ok()
        .flatten()?;
    serde_json::from_str(&json).ok()
}

pub fn save_rule(conn: &Connection, playlist_id: i64, rule: &Rule) -> rusqlite::Result<()> {
    let json = serde_json::to_string(rule).unwrap_or_else(|_| default_rule_json());
    conn.execute(
        "INSERT INTO smart_rules(playlist_id, rules_json) VALUES (?1, ?2)
         ON CONFLICT(playlist_id) DO UPDATE SET rules_json = excluded.rules_json",
        params![playlist_id, json],
    )?;
    conn.execute("UPDATE playlists SET updated_at = ?2 WHERE id = ?1", params![playlist_id, now_secs()])?;
    Ok(())
}

/// 把规则编译成 `(WHERE 子句, 参数列表)`；WHERE 不含 `missing = 0`（由调用方统一加）。
/// 空条件列表表示不筛选。
pub fn compile_where(rule: &Rule, now_secs: i64) -> (String, Vec<rusqlite::types::Value>) {
    use rusqlite::types::Value;
    let mut clauses = Vec::new();
    let mut args: Vec<Value> = Vec::new();
    for c in &rule.conditions {
        if !c.field.ops().contains(&c.op) {
            return (String::new(), Vec::new());
        }
        let col = c.field.column();
        let text_param = |v: &str, args: &mut Vec<Value>| -> usize {
            args.push(Value::Text(v.to_string()));
            args.len()
        };
        let clause = match c.op {
            Op::Equals if c.field.is_text() => match c.value.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                Some(s) => {
                    // lower(col) = lower(?)：ASCII 不区分大小写，中文原样比较
                    let a = text_param(s, &mut args);
                    format!("lower({col}) = lower(?{a})")
                }
                None => return (String::new(), Vec::new()),
            },
            Op::Equals => {
                let Some(n) = c.value.as_i64() else { return (String::new(), Vec::new()) };
                args.push(Value::Integer(n));
                format!("{col} = ?{}", args.len())
            }
            Op::Contains | Op::NotContains => {
                let Some(v) = c.value.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                    return (String::new(), Vec::new());
                };
                let a = text_param(&format!("%{}%", escape_like(v)), &mut args);
                if c.op == Op::Contains {
                    format!("{col} LIKE ?{a} ESCAPE '\\'")
                } else {
                    format!("({col} IS NULL OR {col} NOT LIKE ?{a} ESCAPE '\\')")
                }
            }
            Op::Greater | Op::Less => {
                let Some(n) = c.value.as_i64() else { return (String::new(), Vec::new()) };
                args.push(Value::Integer(n));
                let sym = if c.op == Op::Greater { ">" } else { "<" };
                format!("{col} {sym} ?{}", args.len())
            }
            Op::InRange => {
                let Some(arr) = c.value.as_array().filter(|a| a.len() == 2) else {
                    return (String::new(), Vec::new());
                };
                let (Some(lo), Some(hi)) = (arr[0].as_i64(), arr[1].as_i64()) else {
                    return (String::new(), Vec::new());
                };
                args.push(Value::Integer(lo.min(hi)));
                let a = args.len();
                args.push(Value::Integer(lo.max(hi)));
                let b = args.len();
                format!("{col} BETWEEN ?{a} AND ?{b}")
            }
            Op::IsEmpty => {
                if c.field.is_time() {
                    format!("{col} IS NULL")
                } else {
                    format!("{col} IS NULL OR {col} = ''")
                }
            }
            Op::IsNotEmpty => {
                if c.field.is_time() {
                    format!("{col} IS NOT NULL")
                } else {
                    format!("{col} IS NOT NULL AND {col} != ''")
                }
            }
            Op::WithinDays | Op::BeforeDaysAgo => {
                let Some(n) = c.value.as_i64().filter(|n| *n >= 0) else {
                    return (String::new(), Vec::new());
                };
                args.push(Value::Integer(now_secs - n * 86400));
                if c.op == Op::WithinDays {
                    format!("{col} >= ?{}", args.len())
                } else {
                    format!("{col} IS NOT NULL AND {col} < ?{}", args.len())
                }
            }
        };
        clauses.push(format!("({clause})"));
    }
    if clauses.is_empty() {
        return (String::new(), Vec::new());
    }
    let joiner = if rule.match_logic == MatchLogic::All { " AND " } else { " OR " };
    (format!("({})", clauses.join(joiner)), args)
}

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

/// 在索引上执行智能规则，返回排序后的曲目（只含 `missing = 0`）。
pub fn smart_playlist_tracks(conn: &Connection, playlist_id: i64, now_secs: i64) -> Vec<Track> {
    let Some(rule) = load_rule(conn, playlist_id) else { return Vec::new() };
    // 空规则或损坏规则不匹配任何曲目，但列表本身保留、可在编辑器里修正
    if rule.conditions.is_empty() {
        return Vec::new();
    }
    let (where_sql, args) = compile_where(&rule, now_secs);
    if where_sql.is_empty() {
        return Vec::new();
    }
    let dir = match rule.sort.direction {
        Direction::Asc => "ASC",
        Direction::Desc => "DESC",
    };
    let sort_col = rule.sort.field.sort_sql_column();
    let limit_sql = match rule.limit {
        Some(n) if n > 0 => format!(" LIMIT {n}"),
        _ => String::new(),
    };
    let sql = format!(
        "SELECT {TRACK_COLS} FROM tracks WHERE missing = 0 AND {where_sql} ORDER BY {sort_col} COLLATE NOCASE {dir}, id ASC{limit_sql}"
    );
    let params: Vec<&dyn rusqlite::ToSql> = args.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
    conn.prepare(&sql)
        .and_then(|mut s| s.query_map(params.as_slice(), row_to_track)?.collect::<Result<Vec<_>, _>>())
        .unwrap_or_default()
}

/// 播放统计：开始播放记录一次播放次数与最近播放时间。
pub fn record_play(conn: &Connection, track_id: i64, now_secs: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE tracks SET play_count = play_count + 1, last_played_at = ?2 WHERE id = ?1",
        params![track_id, now_secs],
    )?;
    Ok(())
}

/// 播放统计：记录一次跳过。
pub fn record_skip(conn: &Connection, track_id: i64) -> rusqlite::Result<()> {
    conn.execute("UPDATE tracks SET skip_count = skip_count + 1 WHERE id = ?1", params![track_id])?;
    Ok(())
}

/// 读取设置值。
pub fn get_setting(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", params![key], |r| r.get(0)).optional().ok().flatten()
}

/// 写入设置值。
pub fn set_setting(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}


/// 找出覆盖该路径的已监听文件夹 id。
pub fn folder_covering(conn: &Connection, path: &Path) -> Option<i64> {
    let p = path.to_string_lossy().to_string();
    let folders = list_folders(conn);
    let mut best: Option<(i64, usize)> = None;
    for (id, root) in folders {
        if p == root || p.starts_with(&format!("{root}/")) {
            let len = root.len();
            if best.map(|(_, l)| len > l).unwrap_or(true) {
                best = Some((id, len));
            }
        }
    }
    best.map(|(id, _)| id)
}

/// 确保一个音频文件已入库（如从 Finder 拖入但尚未被监听对账），返回曲目 id。
/// 文件不在任何已监听的音乐文件夹内时返回 `None`。
pub fn ensure_track(conn: &Connection, path: &Path) -> Option<i64> {
    let path_s = path.to_string_lossy().to_string();
    if let Some(t) = conn
        .query_row("SELECT id FROM tracks WHERE path = ?1", params![path_s], |r| r.get::<_, i64>(0))
        .optional()
        .ok()
        .flatten()
    {
        return Some(t);
    }
    let folder_id = folder_covering(conn, path)?;
    let md = std::fs::metadata(path).ok()?;
    if !md.is_file() {
        return None;
    }
    let ext = path.extension().and_then(|x| x.to_str()).map(|x| x.to_ascii_lowercase())?;
    if !AUDIO_EXTS.contains(&ext.as_str()) {
        return None;
    }
    let mtime_ns = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0);
    let meta = parse_track_meta(path)?;
    upsert_track(conn, folder_id, path, md.len() as i64, mtime_ns, file_dates(path, &md), &meta).ok()?;
    conn.query_row("SELECT id FROM tracks WHERE path = ?1", params![path_s], |r| r.get::<_, i64>(0)).ok()
}

/// 读取曲目歌词：旁路 `.lrc` 优先，内嵌标签回退。
pub fn load_track_lyrics(track: &Track) -> crate::media::LyricsDoc {
    use lofty::config::ParseOptions;
    use lofty::file::TaggedFileExt;
    use lofty::prelude::*;
    use lofty::probe::Probe;

    let path = Path::new(&track.path);
    if let Some(lrc) = crate::media::find_lrc_for(path) {
        if let Ok(doc) = crate::media::load_lrc_file(&lrc) {
            if doc != crate::media::LyricsDoc::Empty {
                return doc;
            }
        }
    }
    if !track.has_embedded_lyrics {
        return crate::media::LyricsDoc::Empty;
    }
    let Ok(probe) = Probe::open(path).and_then(|p| p.guess_file_type().map_err(Into::into)) else {
        return crate::media::LyricsDoc::Empty;
    };
    let Ok(tagged) = probe.options(ParseOptions::new().read_cover_art(false)).read() else {
        return crate::media::LyricsDoc::Empty;
    };
    let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else {
        return crate::media::LyricsDoc::Empty;
    };
    let text = tag
        .get_string(ItemKey::Lyrics)
        .or_else(|| tag.get_string(ItemKey::UnsyncLyrics))
        .map(|s| s.to_string());
    match text {
        Some(t) if !t.trim().is_empty() => crate::media::parse_lrc(&t),
        _ => crate::media::LyricsDoc::Empty,
    }
}
