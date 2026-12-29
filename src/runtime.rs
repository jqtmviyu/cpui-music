//! 真实端口实现：rodio 引擎线程、SQLite + 扫描/监听线程、封面线程。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cpui::{Bitmap, Waker};
use lofty::picture::PictureType;

use crate::library::{self, Playlist, PlaylistKind, Rule, Track, TrackSummary};
use crate::media::{self, LyricsDoc};
use crate::ports::{CoverPort, FolderRow, LibraryPort, PlaylistRow, TagEdit, TrackSort, UiSettings};
use crate::session::Session;

/// 数据目录：`~/Library/Application Support/Cpui Music/`。
/// 不用 `ProjectDirs::from`，它会把应用名里的空格换成连字符，这里要保留「Cpui Music」原名。
pub fn data_dir() -> PathBuf {
    directories::ProjectDirs::from_path(PathBuf::from("Cpui Music"))
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

// ---------------------------------------------------------------- 音频

pub use crate::audio::RodioAudio as RealAudio;

// ---------------------------------------------------------------- 封面

#[derive(Debug)]
struct CoverRequest {
    track_id: i64,
    key: String,
    path: PathBuf,
    thumb: bool,
    embedded_first: bool,
}

/// 真实封面端口：后台线程提取、缩放、缓存。
pub struct RealCovers {
    tx: Sender<CoverRequest>,
    done: Arc<Mutex<Vec<(i64, Option<Bitmap>)>>>,
    thumbs_done: Arc<Mutex<Vec<(i64, Option<Bitmap>)>>>,
    waker: Arc<Mutex<Option<Waker>>>,
    embedded_first: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl RealCovers {
    pub fn new(cache_dir: PathBuf) -> RealCovers {
        let _ = std::fs::create_dir_all(&cache_dir);
        let (tx, rx) = channel::<CoverRequest>();
        let done: Arc<Mutex<Vec<(i64, Option<Bitmap>)>>> = Arc::new(Mutex::new(Vec::new()));
        let thumbs_done: Arc<Mutex<Vec<(i64, Option<Bitmap>)>>> = Arc::new(Mutex::new(Vec::new()));
        let waker: Arc<Mutex<Option<Waker>>> = Arc::new(Mutex::new(None));
        let done2 = done.clone();
        let thumbs2 = thumbs_done.clone();
        let waker2 = waker.clone();
        std::thread::spawn(move || {
            while let Ok(first) = rx.recv() {
                // 按通道分批取：大图请求合并最新一条，缩略图请求按 key 去重后全部处理（列表一屏几十张不能丢）
                let mut batch = vec![first];
                while let Ok(next) = rx.try_recv() {
                    batch.push(next);
                }
                let mut big_latest: Option<CoverRequest> = None;
                let mut thumbs: Vec<CoverRequest> = Vec::new();
                for req in batch {
                    if req.thumb {
                        if !thumbs.iter().any(|t: &CoverRequest| t.key == req.key) {
                            thumbs.push(req);
                        }
                    } else {
                        big_latest = Some(req);
                    }
                }
                for req in thumbs {
                    let bmp = load_thumb(&cache_dir, &req);
                    if let Ok(mut d) = thumbs2.lock() {
                        d.push((req.track_id, bmp));
                    }
                }
                if let Some(req) = big_latest {
                    let bmp = load_cover(&cache_dir, &req);
                    if let Ok(mut d) = done2.lock() {
                        d.push((req.track_id, bmp));
                    }
                }
                if let Some(w) = waker2.lock().ok().and_then(|w| w.clone()) {
                    w.wake();
                }
            }
        });
        RealCovers { tx, done, thumbs_done, waker, embedded_first: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)) }
    }

    /// 设置「优先读取内嵌封面」（关则优先使用同目录 cover/folder 封面文件）。
    pub fn set_embedded_cover_first(&self, on: bool) {
        self.embedded_first.store(on, std::sync::atomic::Ordering::Relaxed);
    }
}

fn cache_path(cache_dir: &Path, key: &str) -> PathBuf {
    cache_dir.join(format!("{key}.jpg"))
}

fn thumb_cache_path(cache_dir: &Path, key: &str) -> PathBuf {
    cache_dir.join(format!("{key}.64.jpg"))
}

fn raw_cover_bytes(path: &Path, embedded_first: bool) -> Option<Vec<u8>> {
    let folder_file = || path.parent().and_then(media::find_cover_file).and_then(|p| std::fs::read(p).ok());
    if embedded_first {
        embedded_cover(path).or_else(folder_file)
    } else {
        folder_file().or_else(|| embedded_cover(path))
    }
}

fn load_thumb(cache_dir: &Path, req: &CoverRequest) -> Option<Bitmap> {
    let cached = thumb_cache_path(cache_dir, &req.key);
    if let Ok(bytes) = std::fs::read(&cached) {
        if let Ok(b) = Bitmap::from_jpeg(&bytes) {
            return Some(b);
        }
    }
    // 若已有 512 大图缓存直接缩，省去再次读音频文件；否则直接解内嵌原始图并缩略（thumbnail_exact 走快速滤波）
    let big_cache = cache_path(cache_dir, &req.key);
    let raw = std::fs::read(big_cache).ok().or_else(|| raw_cover_bytes(&req.path, req.embedded_first))?;
    let img = image::load_from_memory(&raw).ok()?;
    let rgba = img.thumbnail_exact(64, 64).to_rgba8();
    if let Some(jpeg) = media::encode_jpeg(rgba.as_raw(), 64, 64) {
        let _ = std::fs::write(&cached, &jpeg);
    }
    Bitmap::from_rgba(64, 64, rgba.into_raw())
}

fn load_cover(cache_dir: &Path, req: &CoverRequest) -> Option<Bitmap> {
    let cached = cache_path(cache_dir, &req.key);
    if let Ok(bytes) = std::fs::read(&cached) {
        if let Ok(b) = Bitmap::from_jpeg(&bytes) {
            return Some(b);
        }
    }
    // 读内嵌封面（优先正面 CoverFront / Media，其它类型兜底），否则本地封面文件
    let raw = raw_cover_bytes(&req.path, req.embedded_first)?;
    let (w, h, rgba) = media::cover_to_rgba_512(&raw)?;
    if let Some(jpeg) = media::encode_jpeg(&rgba, w, h) {
        let _ = std::fs::write(&cached, &jpeg);
    }
    Bitmap::from_rgba(w, h, rgba)
}

fn embedded_cover(path: &Path) -> Option<Vec<u8>> {
    use lofty::config::ParseOptions;
    use lofty::file::TaggedFileExt;
    use lofty::probe::Probe;

    // read_properties(false) 跳过音频帧/码率分析，只读标签头与内嵌图，大幅加快扫图速度
    let probe = Probe::open(path).ok()?.guess_file_type().ok()?;
    let tagged = probe.options(ParseOptions::new().read_properties(false).read_cover_art(true)).read().ok()?;
    // 遍历所有标签块收集图片（FLAC 图片块 + Vorbis/ID3v2 都可能在，跨 tag 合并才不会漏）
    let all_pics: Vec<_> = tagged.tags().iter().flat_map(|t| t.pictures().iter()).collect();
    let find_type = |wanted: &[PictureType]| -> Option<&lofty::picture::Picture> {
        wanted.iter().find_map(|wt| all_pics.iter().find(|p| p.pic_type() == *wt)).copied()
    };
    // 优先级：Front Cover → Media（CD/盘标封面，大量日音资源存在这里）→ Other → 其它非图标类型
    let pic = find_type(&[PictureType::CoverFront])
        .or_else(|| find_type(&[PictureType::Media]))
        .or_else(|| find_type(&[PictureType::Other]))
        .or_else(|| all_pics.iter().find(|p| !matches!(p.pic_type(), PictureType::Icon | PictureType::OtherIcon | PictureType::BrightFish)).copied())
        .or_else(|| all_pics.first().copied())?;
    if pic.data().is_empty() {
        return None;
    }
    Some(pic.data().to_vec())
}

impl CoverPort for RealCovers {
    fn request(&mut self, track_id: i64, key: String, path: PathBuf) {
        let embedded_first = self.embedded_first.load(std::sync::atomic::Ordering::Relaxed);
        let _ = self.tx.send(CoverRequest { track_id, key, path, thumb: false, embedded_first });
    }
    fn poll(&mut self) -> Vec<(i64, Option<Bitmap>)> {
        self.done.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default()
    }
    fn request_thumb(&mut self, track_id: i64, key: String, path: PathBuf) {
        let embedded_first = self.embedded_first.load(std::sync::atomic::Ordering::Relaxed);
        let _ = self.tx.send(CoverRequest { track_id, key, path, thumb: true, embedded_first });
    }
    fn poll_thumbs(&mut self) -> Vec<(i64, Option<Bitmap>)> {
        self.thumbs_done.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default()
    }
    fn set_waker(&self, w: Waker) {
        if let Ok(mut slot) = self.waker.lock() {
            *slot = Some(w);
        }
    }
    fn set_embedded_cover_first(&self, on: bool) {
        self.embedded_first.store(on, std::sync::atomic::Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------- 音乐库

enum IndexCommand {
    AddFolder(PathBuf, mpsc::Sender<Result<(), String>>),
    RemoveFolder(i64, mpsc::Sender<Result<(), String>>),
    Rescan(mpsc::Sender<Result<(), String>>),
    EnsureTracks(Vec<PathBuf>, mpsc::Sender<Result<Vec<i64>, String>>),
    Write(WriteOp, mpsc::Sender<Result<WriteReply, String>>),
}

enum WriteReply {
    Unit,
    Id(i64),
}

enum WriteOp {
    CreatePlaylist(String, PlaylistKind),
    RenamePlaylist(i64, String),
    DeletePlaylist(i64),
    ReorderPlaylists(Vec<i64>),
    AddTracks(i64, Vec<i64>),
    RemoveTrackAt(i64, usize),
    MoveTrack(i64, usize, usize),
    SaveRule(i64, Rule),
    RecordPlay(i64),
    RecordSkip(i64),
    SetSetting(String, String),
    TrashFile(i64),
    EditFile(i64, String, TagEdit),
}

/// 把文件移入系统废纸篓（使用 NSFileManager，免弹「控制访达」授权框）并立即在库中标缺失。
fn trash_file_in_library(conn: &rusqlite::Connection, track_id: i64) -> rusqlite::Result<(), String> {
    let path: String = conn
        .query_row("SELECT path FROM tracks WHERE id = ?1", rusqlite::params![track_id], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if Path::new(&path).exists() {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut ctx = trash::TrashContext::new();
        ctx.set_delete_method(DeleteMethod::NsFileManager);
        ctx.delete(&path).map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrTrashFailed, &[("e", &e.to_string())]))?;
    }
    library::mark_track_missing(conn, track_id).map_err(|e| e.to_string())
}

/// 在索引线程写连接上执行：先写标签，再按需重命名文件，最后原地更新库内行（保留歌单引用）。
fn edit_file_in_library(conn: &rusqlite::Connection, track_id: i64, new_stem: &str, tags: &TagEdit) -> Result<(), String> {
    let old_path_s: String = conn
        .query_row("SELECT path FROM tracks WHERE id = ?1", rusqlite::params![track_id], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let old_path = PathBuf::from(&old_path_s);
    let has_tags = !tags.is_empty();
    if has_tags {
        crate::files::write_tags(&old_path, tags)?;
    }
    let dest = crate::files::renamed_path(&old_path, new_stem)?;
    if dest != old_path {
        std::fs::rename(&old_path, &dest).map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrRenameFailed, &[("e", &e.to_string())]))?;
        library::relocate_track(conn, track_id, &dest).map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrUpdateIndex, &[("e", &e.to_string())]))?;
    } else if has_tags {
        // 只改标签时也要立刻更新 size/mtime 与标签列，否则 reconcile 要等下次扫描
        library::relocate_track(conn, track_id, &old_path).map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrUpdateIndex, &[("e", &e.to_string())]))?;
    }
    Ok(())
}

/// 真实音乐库端口：UI 用只读连接查询，所有写操作发给持有唯一写连接的索引线程。
pub struct RealLibrary {
    reader: Mutex<rusqlite::Connection>,
    index_gen: Arc<AtomicU64>,
    scanning: Arc<Mutex<Option<(usize, usize)>>>,
    tx: Sender<IndexCommand>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl RealLibrary {
    pub fn new(db_path: PathBuf, cache_dir: PathBuf) -> RealLibrary {
        if let Some(parent) = db_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::create_dir_all(&cache_dir);
        let writer = open_conn(&db_path).expect("open library db");
        library::init_schema(&writer).expect("init schema");
        let reader = rusqlite::Connection::open_with_flags(
            &db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .expect("open reader");
        reader.pragma_update(None, "busy_timeout", 3000).expect("set busy_timeout");
        reader.pragma_update(None, "cache_size", -8192).expect("set cache_size");
        reader.pragma_update(None, "temp_store", "MEMORY").expect("set temp_store");
        let index_gen = Arc::new(AtomicU64::new(1));
        let scanning: Arc<Mutex<Option<(usize, usize)>>> = Arc::new(Mutex::new(None));
        let waker: Arc<Mutex<Option<Waker>>> = Arc::new(Mutex::new(None));
        let (tx, rx) = channel::<IndexCommand>();
        let gen2 = index_gen.clone();
        let scan2 = scanning.clone();
        let w2 = waker.clone();
        std::thread::spawn(move || {
            index_thread(writer, rx, gen2, scan2, w2);
        });
        RealLibrary {
            reader: Mutex::new(reader),
            index_gen,
            scanning,
            tx,
            waker,
        }
    }

    fn read<T>(&self, f: impl FnOnce(&rusqlite::Connection) -> T) -> T {
        let conn = self.reader.lock().unwrap_or_else(|e| e.into_inner());
        f(&conn)
    }

    fn send_write(&self, op: WriteOp) -> Result<WriteReply, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx.send(IndexCommand::Write(op, reply_tx)).map_err(|e| e.to_string())?;
        reply_rx.recv().map_err(|e| e.to_string())?
    }
}

fn open_conn(path: &Path) -> rusqlite::Result<rusqlite::Connection> {
    let conn = rusqlite::Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 3000)?;
    Ok(conn)
}

fn now_unix_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn bump(index_gen: &AtomicU64, waker: &Mutex<Option<Waker>>) {
    index_gen.fetch_add(1, Ordering::Release);
    if let Some(w) = waker.lock().ok().and_then(|w| w.clone()) {
        w.wake();
    }
}

/// 正在后台分块扫描的一个音乐文件夹。
struct ScanJob {
    folder_id: i64,
    files: std::collections::VecDeque<PathBuf>,
    total: usize,
}

fn index_thread(
    conn: rusqlite::Connection,
    rx: Receiver<IndexCommand>,
    index_gen: Arc<AtomicU64>,
    scanning: Arc<Mutex<Option<(usize, usize)>>>,
    waker: Arc<Mutex<Option<Waker>>>,
) {
    let (ev_tx, ev_rx) = channel::<PathBuf>();
    let mut watchers: HashMap<i64, notify::RecommendedWatcher> = HashMap::new();
    let watch_one = |path: &Path, ev_tx: Sender<PathBuf>| -> Option<notify::RecommendedWatcher> {
        use notify::Watcher;
        let cfg = notify::Config::default().with_fsevent_latency(Duration::from_millis(100));
        let mut watcher = notify::RecommendedWatcher::new(
            move |res: Result<notify::Event, notify::Error>| {
                if let Ok(ev) = res {
                    for p in ev.paths {
                        let _ = ev_tx.send(p);
                    }
                }
            },
            cfg,
        )
        .ok()?;
        watcher.watch(path, notify::RecursiveMode::Recursive).ok()?;
        Some(watcher)
    };

    let enqueue_scan = |fid: i64, root: PathBuf, jobs: &mut std::collections::VecDeque<ScanJob>| {
        // 已经排队的同文件夹扫描合并掉，只扫一次最新状态
        jobs.retain(|j| j.folder_id != fid);
        let files = library::list_audio_files_recursive(&root);
        let total = files.len();
        jobs.push_back(ScanJob { folder_id: fid, files: files.into(), total });
    };

    // 重启启动时把已注册的文件夹排进扫描队列，不阻塞线程先进入循环（界面立即可用）
    let mut scan_jobs: std::collections::VecDeque<ScanJob> = std::collections::VecDeque::new();
    let mut last_scan_notify = Instant::now() - Duration::from_secs(1);
    for (fid, path) in library::list_folders(&conn) {
        if let Some(w) = watch_one(Path::new(&path), ev_tx.clone()) {
            watchers.insert(fid, w);
        }
        enqueue_scan(fid, PathBuf::from(path), &mut scan_jobs);
    }

    let mut pending: Vec<PathBuf> = Vec::new();
    let mut first_event_at: Option<Instant> = None;
    let mut last_event_at: Option<Instant> = None;

    loop {
        let cmd = if scan_jobs.is_empty() {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(c) => Ok(c),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(std::sync::mpsc::RecvTimeoutError::Timeout),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(std::sync::mpsc::RecvTimeoutError::Disconnected),
            }
        } else {
            rx.try_recv().map_err(|e| match e {
                std::sync::mpsc::TryRecvError::Empty => std::sync::mpsc::RecvTimeoutError::Timeout,
                std::sync::mpsc::TryRecvError::Disconnected => std::sync::mpsc::RecvTimeoutError::Disconnected,
            })
        };
        match cmd {
            Ok(IndexCommand::AddFolder(path, reply)) => {
                // 只写一行 folders 并注册监听，立即回复 UI；全量扫描放进队列后台分批跑
                let res = match library::add_folder(&conn, &path) {
                    Ok(fid) => match watch_one(&path, ev_tx.clone()) {
                        Some(w) => {
                            watchers.insert(fid, w);
                            enqueue_scan(fid, path.clone(), &mut scan_jobs);
                            Ok(())
                        }
                        None => {
                            let _ = library::remove_folder(&conn, fid);
                            Err(crate::i18n::tr_fmt(crate::i18n::Key::ErrWatchFolder, &[("path", &path.display().to_string())]))
                        }
                    },
                    Err(e) => Err(e),
                };
                let _ = reply.send(res);
                bump(&index_gen, &waker);
            }
            Ok(IndexCommand::RemoveFolder(id, reply)) => {
                let res = library::remove_folder(&conn, id).map_err(|e| e.to_string());
                if res.is_ok() {
                    watchers.remove(&id);
                    scan_jobs.retain(|j| j.folder_id != id);
                }
                let _ = reply.send(res);
                bump(&index_gen, &waker);
            }
            Ok(IndexCommand::Rescan(reply)) => {
                for (fid, path) in library::list_folders(&conn) {
                    enqueue_scan(fid, PathBuf::from(path), &mut scan_jobs);
                }
                let _ = reply.send(Ok(()));
                bump(&index_gen, &waker);
            }
            Ok(IndexCommand::EnsureTracks(paths, reply)) => {
                let mut files = Vec::new();
                for p in &paths {
                    collect_files(p, &mut files);
                }
                let res: Result<Vec<i64>, String> = (|| {
                    let mut ids = Vec::new();
                    for f in &files {
                        match library::ensure_track(&conn, f) {
                            Some(id) => ids.push(id),
                            None => return Err(crate::i18n::tr_fmt(crate::i18n::Key::ErrAddContainingFolder, &[("path", &f.display().to_string())])),
                        }
                    }
                    Ok(ids)
                })();
                if res.as_ref().map(|v| !v.is_empty()).unwrap_or(false) {
                    bump(&index_gen, &waker);
                }
                let _ = reply.send(res);
            }
            Ok(IndexCommand::Write(op, reply)) => {
                let res = run_write_op(&conn, op);
                let changed = res.is_ok();
                let _ = reply.send(res);
                if changed {
                    bump(&index_gen, &waker);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }

        // 后台分块扫描：每轮只处理 50 个文件（一个事务），批间回到循环接收 UI 命令，界面始终跟手
        let finished_current = if let Some(job) = scan_jobs.front_mut() {
            let take_n = job.files.len().min(100);
            let batch: Vec<PathBuf> = job.files.drain(..take_n).collect();
            let total = job.total.max(1);
            let done = total - job.files.len();
            if let Ok(mut s) = scanning.lock() {
                *s = Some((done.min(total), total));
            }
            let changed = library::upsert_audio_files(&conn, job.folder_id, &batch).unwrap_or(0) > 0;
            let finished = job.files.is_empty();
            let fid = job.folder_id;
            (Some((done, total)), finished, changed, fid)
        } else {
            (None, false, false, 0)
        };
        if let (Some(_), finished, changed, fid) = finished_current {
            let mut next_total = None;
            if finished {
                scan_jobs.pop_front();
                if library::mark_missing_in_folder(&conn, fid).unwrap_or(0) > 0 {
                    bump(&index_gen, &waker);
                }
                if let Some(next) = scan_jobs.front() {
                    next_total = Some((0, next.total.max(1)));
                }
            }
            if let Ok(mut s) = scanning.lock() {
                *s = next_total;
            }
            if finished || (changed && last_scan_notify.elapsed() >= Duration::from_millis(300)) {
                last_scan_notify = Instant::now();
                bump(&index_gen, &waker);
            } else if finished {
                if let Some(w) = waker.lock().ok().and_then(|w| w.clone()) {
                    w.wake();
                }
            }
        }

        // 合并监听事件：250ms 静默或距首个事件满 1s 时按目录去重对账（扫描进行中延后处理，避免边扫边重扫）
        while let Ok(p) = ev_rx.try_recv() {
            let now = Instant::now();
            if first_event_at.is_none() {
                first_event_at = Some(now);
            }
            last_event_at = Some(now);
            let dir = if p.is_dir() {
                if p.exists() { p } else { p.parent().map(|x| x.to_path_buf()).unwrap_or_default() }
            } else {
                p.parent().map(|x| x.to_path_buf()).unwrap_or_default()
            };
            if !pending.contains(&dir) {
                pending.push(dir);
            }
        }
        let quiet = last_event_at.map(|t| t.elapsed() >= Duration::from_millis(250)).unwrap_or(false);
        let max_wait = first_event_at.map(|t| t.elapsed() >= Duration::from_secs(1)).unwrap_or(false);
        if scan_jobs.is_empty() && !pending.is_empty() && (quiet || max_wait) {
            let mut changed = false;
            let folders = library::list_folders(&conn);
            for dir in std::mem::take(&mut pending) {
                let dir_str = dir.to_string_lossy().to_string();
                let matched = folders
                    .iter()
                    .find(|(_, root)| dir_str == *root || dir_str.starts_with(&format!("{root}/")))
                    .or_else(|| {
                        let parent = dir.parent()?.to_string_lossy().to_string();
                        folders.iter().find(|(_, root)| &parent == root || parent.starts_with(&format!("{root}/")))
                    });
                if let Some((fid, _)) = matched {
                    if library::reconcile_dir(&conn, *fid, &dir).unwrap_or(true) {
                        changed = true;
                    }
                }
            }
            first_event_at = None;
            last_event_at = None;
            if changed {
                bump(&index_gen, &waker);
            } else if let Some(w) = waker.lock().ok().and_then(|w| w.clone()) {
                w.wake();
            }
        }
    }
}

/// 在索引线程的写连接上执行一个写操作。
fn run_write_op(conn: &rusqlite::Connection, op: WriteOp) -> Result<WriteReply, String> {
    let r: rusqlite::Result<WriteReply> = match op {
        WriteOp::CreatePlaylist(name, kind) => library::create_playlist(conn, &name, kind).map(WriteReply::Id),
        WriteOp::RenamePlaylist(id, name) => library::rename_playlist(conn, id, &name).map(|_| WriteReply::Unit),
        WriteOp::DeletePlaylist(id) => library::delete_playlist(conn, id).map(|_| WriteReply::Unit),
        WriteOp::ReorderPlaylists(ids) => library::reorder_playlists(conn, &ids).map(|_| WriteReply::Unit),
        WriteOp::AddTracks(pid, ids) => library::playlist_add_tracks(conn, pid, &ids).map(|_| WriteReply::Unit),
        WriteOp::RemoveTrackAt(pid, idx) => library::playlist_remove_at(conn, pid, idx).map(|_| WriteReply::Unit),
        WriteOp::MoveTrack(pid, from, to) => library::playlist_move(conn, pid, from, to).map(|_| WriteReply::Unit),
        WriteOp::SaveRule(pid, rule) => library::save_rule(conn, pid, &rule).map(|_| WriteReply::Unit),
        WriteOp::RecordPlay(id) => library::record_play(conn, id, now_unix_secs()).map(|_| WriteReply::Unit),
        WriteOp::RecordSkip(id) => library::record_skip(conn, id).map(|_| WriteReply::Unit),
        WriteOp::SetSetting(key, val) => library::set_setting(conn, &key, &val).map(|_| WriteReply::Unit),
        WriteOp::TrashFile(id) => return trash_file_in_library(conn, id).map(|_| WriteReply::Unit),
        WriteOp::EditFile(id, stem, tags) => return edit_file_in_library(conn, id, &stem, &tags).map(|_| WriteReply::Unit),
    };
    r.map_err(|e| e.to_string())
}

impl LibraryPort for RealLibrary {
    fn index_gen(&self) -> u64 {
        self.index_gen.load(Ordering::Acquire)
    }
    fn playlists(&self) -> Vec<PlaylistRow> {
        self.read(|c| {
            let mut rows: Vec<PlaylistRow> = library::list_playlists(c)
                .into_iter()
                .map(|p| {
                    let count = library::playlist_count(c, &p);
                    PlaylistRow { playlist: p, count }
                })
                .collect();
            // 内置媒体库始终置顶、汇总所有索引曲目
            rows.insert(0, PlaylistRow { playlist: library::builtin_library_playlist(), count: library::playlist_count(c, &library::builtin_library_playlist()) });
            rows
        })
    }
    fn playlist_tracks(&self, p: &Playlist, sort: Option<TrackSort>) -> Vec<TrackSummary> {
        self.read(|c| library::track_summaries_for(c, p, now_unix_secs(), sort))
    }
    fn search_tracks(&self, query: &str, sort: Option<TrackSort>) -> Vec<TrackSummary> {
        self.read(|c| library::search_tracks(c, query, sort))
    }
    fn playlist_track_ids(&self, p: &Playlist, sort: Option<TrackSort>) -> Vec<i64> {
        self.read(|c| library::playlist_track_ids_for(c, p, sort))
    }
    fn track(&self, id: i64) -> Option<Track> {
        self.read(|c| library::get_track(c, id))
    }
    fn folders(&self) -> Vec<FolderRow> {
        self.read(|c| {
            let counts = library::folder_counts(c);
            library::list_folders(c)
                .into_iter()
                .map(|(id, path)| {
                    let count = counts.iter().find(|(cid, _)| *cid == id).map(|(_, n)| *n).unwrap_or(0);
                    FolderRow { id, path, count }
                })
                .collect()
        })
    }
    fn scanning_progress(&self) -> Option<(usize, usize)> {
        *self.scanning.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn add_folder(&mut self, path: &Path) -> Result<(), String> {
        // 先在 UI 侧用缓存查询快速给出重复/嵌套提示，再由索引线程落库
        let folders = self.folders();
        let path_s = path.to_string_lossy().to_string();
        for f in &folders {
            if path_s == f.path || path_s.starts_with(&format!("{}/", f.path)) || f.path.starts_with(&format!("{path_s}/")) {
                return Err(crate::i18n::tr_fmt(crate::i18n::Key::ErrFolderAlreadyWatched, &[("path", &f.path)]));
            }
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx.send(IndexCommand::AddFolder(path.to_path_buf(), reply_tx)).map_err(|e| e.to_string())?;
        reply_rx.recv().map_err(|e| e.to_string())?
    }
    fn remove_folder(&mut self, id: i64) -> Result<(), String> {
        if id == library::BUILTIN_LIBRARY_PLAYLIST_ID {
            return Err(crate::i18n::tr(crate::i18n::Key::ErrBuiltinCannotRemove).into());
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx.send(IndexCommand::RemoveFolder(id, reply_tx)).map_err(|e| e.to_string())?;
        reply_rx.recv().map_err(|e| e.to_string())?
    }
    fn rescan(&mut self) -> Result<(), String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx.send(IndexCommand::Rescan(reply_tx)).map_err(|e| e.to_string())?;
        reply_rx.recv().map_err(|e| e.to_string())?
    }
    fn create_playlist(&mut self, name: &str, kind: PlaylistKind) -> Result<i64, String> {
        match self.send_write(WriteOp::CreatePlaylist(name.to_string(), kind))? {
            WriteReply::Id(id) => Ok(id),
            WriteReply::Unit => Err(crate::i18n::tr(crate::i18n::Key::ErrCreatePlaylistNoId).into()),
        }
    }
    fn rename_playlist(&mut self, id: i64, name: &str) -> Result<(), String> {
        self.send_write(WriteOp::RenamePlaylist(id, name.to_string())).map(|_| ())
    }
    fn delete_playlist(&mut self, id: i64) -> Result<(), String> {
        if id == library::BUILTIN_LIBRARY_PLAYLIST_ID {
            return Err(crate::i18n::tr(crate::i18n::Key::ErrBuiltinCannotDelete).into());
        }
        self.send_write(WriteOp::DeletePlaylist(id)).map(|_| ())
    }
    fn reorder_playlists(&mut self, ids: &[i64]) -> Result<(), String> {
        self.send_write(WriteOp::ReorderPlaylists(ids.to_vec())).map(|_| ())
    }
    fn add_tracks(&mut self, playlist_id: i64, track_ids: &[i64]) -> Result<(), String> {
        self.send_write(WriteOp::AddTracks(playlist_id, track_ids.to_vec())).map(|_| ())
    }
    fn remove_track_at(&mut self, playlist_id: i64, index: usize) -> Result<(), String> {
        self.send_write(WriteOp::RemoveTrackAt(playlist_id, index)).map(|_| ())
    }
    fn move_track(&mut self, playlist_id: i64, from: usize, to: usize) -> Result<(), String> {
        self.send_write(WriteOp::MoveTrack(playlist_id, from, to)).map(|_| ())
    }
    fn ensure_tracks(&mut self, paths: &[PathBuf]) -> Result<Vec<i64>, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx.send(IndexCommand::EnsureTracks(paths.to_vec(), reply_tx)).map_err(|e| e.to_string())?;
        reply_rx.recv().map_err(|e| e.to_string())?
    }
    fn load_rule(&self, playlist_id: i64) -> Option<Rule> {
        self.read(|c| library::load_rule(c, playlist_id))
    }
    fn save_rule(&mut self, playlist_id: i64, rule: &Rule) -> Result<(), String> {
        self.send_write(WriteOp::SaveRule(playlist_id, rule.clone())).map(|_| ())
    }
    fn load_lyrics(&self, track: &Track) -> LyricsDoc {
        library::load_track_lyrics(track)
    }
    fn record_play(&mut self, track_id: i64) -> Result<(), String> {
        self.send_write(WriteOp::RecordPlay(track_id)).map(|_| ())
    }
    fn record_skip(&mut self, track_id: i64) -> Result<(), String> {
        self.send_write(WriteOp::RecordSkip(track_id)).map(|_| ())
    }
    fn load_session(&self) -> Option<Session> {
        self.read(|c| library::get_setting(c, "session")).and_then(|s| serde_json::from_str(&s).ok())
    }
    fn save_session(&self, session: &Session) {
        if let Ok(json) = serde_json::to_string(session) {
            let _ = self.send_write(WriteOp::SetSetting("session".into(), json));
        }
    }
    fn load_ui(&self) -> UiSettings {
        let mut settings: UiSettings = self.read(|c| library::get_setting(c, "ui"))
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        settings.sanitize_columns();
        settings
    }
    fn save_ui(&self, ui: &UiSettings) {
        if let Ok(json) = serde_json::to_string(ui) {
            let _ = self.send_write(WriteOp::SetSetting("ui".into(), json));
        }
    }
    fn trash_track_file(&self, track_id: i64) -> Result<(), String> {
        self.send_write(WriteOp::TrashFile(track_id)).map(|_| ())
    }
    fn read_tag_entries(&self, track_id: i64) -> Vec<crate::ports::TagEntry> {
        let path: Option<String> = self.reader.lock().ok().and_then(|c| {
            c.query_row("SELECT path FROM tracks WHERE id = ?1", rusqlite::params![track_id], |r| r.get(0)).ok()
        });
        path.map(|p| crate::files::read_tag_entries(std::path::Path::new(&p))).unwrap_or_default()
    }

    fn edit_track_file(&self, track_id: i64, new_stem: &str, tags: &TagEdit) -> Result<(), String> {
        self.send_write(WriteOp::EditFile(track_id, new_stem.to_string(), tags.clone())).map(|_| ())
    }
    fn reveal_track_in_finder(&self, track_id: i64) -> Result<(), String> {
        let path: String = self
            .read(|c| c.query_row("SELECT path FROM tracks WHERE id = ?1", rusqlite::params![track_id], |r| r.get(0)))
            .map_err(|e| e.to_string())?;
        let p = Path::new(&path);
        if !p.exists() {
            return Err(crate::i18n::tr(crate::i18n::Key::ErrFileNotFound).into());
        }
        // macOS 的 `open -R` 会打开访达并选中该文件
        let status = std::process::Command::new("open").arg("-R").arg(p).status().map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrOpenFinder, &[("e", &e.to_string())]))?;
        if status.success() {
            Ok(())
        } else {
            Err(crate::i18n::tr(crate::i18n::Key::ErrOpenFinderFailed).into())
        }
    }
    fn set_waker(&self, w: Waker) {
        if let Ok(mut slot) = self.waker.lock() {
            *slot = Some(w);
        }
    }
}

fn collect_files(path: &Path, out: &mut Vec<PathBuf>) {
    // 隐藏文件与隐藏目录不进入普通播放列表
    if path.file_name().map(|n| n.to_string_lossy().starts_with('.')).unwrap_or(false) {
        return;
    }
    if path.is_dir() {
        if let Ok(entries) = std::fs::read_dir(path) {
            for e in entries.flatten() {
                collect_files(&e.path(), out);
            }
        }
    } else if path.is_file() {
        let ext = path.extension().and_then(|x| x.to_str()).map(|x| x.to_ascii_lowercase());
        if ext.as_deref().is_some_and(|x| library::AUDIO_EXTS.contains(&x)) {
            out.push(path.to_path_buf());
        }
    }
}
