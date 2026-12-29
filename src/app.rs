//! 应用对象：三栏界面、对话框、播放会话与后台端口。
//!
//! 这是界面测试的最高接缝；界面只通过 `AudioPort` / `LibraryPort` / `CoverPort` 与后台交互。

use std::path::PathBuf;
use std::time::Duration;

use cpui::{
    Align, App, Appearance, Bitmap, FileDialog, FontSpec, IconName, Keymap,
    CursorIcon, Options, Sizing, Style, Theme, ToastPosition, Ui, Window,
};

use crate::audio::{EngineCommand, EngineSnapshot, PlaybackState, TrackRef};
use crate::i18n::{self, Key, Language, tr, tr_fmt, tr_n};
use crate::library::{self, Condition, Direction, Field, MatchLogic, Op, PlaylistKind, Rule, Sort, Track, TrackSummary};
use crate::macos_menu::NativeMenuEvent;
use crate::media::{self, LyricsDoc};
use crate::ports::{AudioPort, ColumnId, ColumnSpec, CoverPort, LibraryPort, PlaylistRow, TagEdit, ThemeMode, TrackSort, UiSettings, default_columns, gain_for_volume};
use crate::session::{Advance, PlayMode, PlaySession, Repeat};
use crate::theme::{appearance_for, theme_for};

// ---------------------------------------------------------------- Actions

cpui::actions! {
    /// 窗口内快捷键动作。
    pub enum Action {
        PlayPause = "play-pause",
        Next = "next",
        Prev = "prev",
        OpenSettings = "open-settings",
        NewPlaylist = "new-playlist",
        NewSmartPlaylist = "new-smart-playlist",
        Rescan = "rescan",
        TogglePlayMode = "toggle-play-mode",
        FocusSearch = "focus-search",
    }
}

/// 默认键位表。
pub fn default_keymap() -> Keymap {
    Keymap::new()
        .bind("space", Action::PlayPause)
        .bind("mod-right", Action::Next)
        .bind("mod-left", Action::Prev)
        .bind("mod-,", Action::OpenSettings)
        .bind("mod-n", Action::NewPlaylist)
        .bind("mod-shift-n", Action::NewSmartPlaylist)
        .bind("f5", Action::Rescan)
        .bind("mod-f", Action::FocusSearch)
}

/// 启动选项（integrated title bar 保留原生红绿灯融入左上角，主题跟随系统外观）。
pub fn app_options() -> Options {
    let mut fonts = cpui::FontSet::default();
    fonts.ui.insert(0, FontSpec::Name("PingFang SC".into()));
    fonts.cjk_language = Some("zh-CN".into());
    #[allow(unused_mut)]
    let mut opts = Options::new(crate::APP_NAME);
    #[cfg(not(target_os = "macos"))]
    {
        opts = opts.icon(crate::app_icon::bitmap().expect("embedded app icon is a valid PNG"));
    }
    opts.size(1280, 800)
        .min_size(980, 620)
        .integrated_title_bar(true)
        .appearance(Appearance::System)
        .themes(theme_for(false, None), theme_for(true, None))
        .fonts(fonts)
        .keymap(default_keymap())
        .locale(Language::ZhCn.locale())
}

/// 构造浅色主题（保留供外部兼容调用）。
pub fn light_theme(accent: [u8; 3]) -> Theme {
    theme_for(false, Some(accent))
}

/// 用矢量线绘制 Repeat-1 图标：两条弧线+箭头（留足边距不贴边不裁切），中央独立数字「1」，视觉与系统 Repeat 图标一致。
/// 路径按 20×20 设计稿绘制，再按目标尺寸等比缩放，保证与其他内置图标一样大。
fn draw_repeat_one_icon(p: &mut cpui::Painter<'_>, color: cpui::Color, size: f32) {
    use cpui::{LineCap, Path, StrokeStyle};
    let k = size / 20.0;
    let style = StrokeStyle::new(1.7 * k).cap(LineCap::Round);
    // 上支弧线与右端箭头
    let mut upper = Path::new();
    upper.move_to(4.0 * k, 8.0 * k);
    upper.cubic_to(4.0 * k, 5.4 * k, 5.4 * k, 5.0 * k, 8.0 * k, 5.0 * k);
    upper.line_to(15.4 * k, 5.0 * k);
    let mut tip_u = Path::new();
    tip_u.move_to(13.0 * k, 2.8 * k);
    tip_u.line_to(15.8 * k, 5.0 * k);
    tip_u.line_to(13.0 * k, 7.2 * k);
    // 下支弧线与左端箭头
    let mut lower = Path::new();
    lower.move_to(16.0 * k, 12.2 * k);
    lower.cubic_to(16.0 * k, 14.8 * k, 14.6 * k, 15.2 * k, 12.0 * k, 15.2 * k);
    lower.line_to(4.6 * k, 15.2 * k);
    let mut tip_l = Path::new();
    tip_l.move_to(7.0 * k, 13.0 * k);
    tip_l.line_to(4.2 * k, 15.2 * k);
    tip_l.line_to(7.0 * k, 17.4 * k);
    for path in [&upper, &tip_u, &lower, &tip_l] {
        p.stroke_path(path, style, color);
    }
    // 中央 1：粗笔画数字 1（竖干 + 小撇），不与上下弧线重叠
    let mut one = Path::new();
    one.move_to(8.5 * k, 9.4 * k);
    one.line_to(10.1 * k, 8.3 * k);
    one.line_to(10.1 * k, 12.4 * k);
    p.stroke_path(&one, StrokeStyle::new(1.8 * k).cap(LineCap::Round), color);
}

/// 顺序播放图标：三条列表线加向右的箭头，与循环箭头的歌单重复区分开。
fn draw_sequential_icon(p: &mut cpui::Painter<'_>, color: cpui::Color, size: f32) {
    use cpui::{LineCap, Path, StrokeStyle};
    let k = size / 20.0;
    let style = StrokeStyle::new(1.7 * k).cap(LineCap::Round);
    let mut rows = Path::new();
    rows.move_to(3.8 * k, 6.0 * k);
    rows.line_to(10.8 * k, 6.0 * k);
    rows.move_to(3.8 * k, 10.0 * k);
    rows.line_to(10.8 * k, 10.0 * k);
    rows.move_to(3.8 * k, 14.0 * k);
    rows.line_to(10.8 * k, 14.0 * k);
    let mut arrow = Path::new();
    arrow.move_to(12.2 * k, 10.0 * k);
    arrow.line_to(17.2 * k, 10.0 * k);
    let mut tip = Path::new();
    tip.move_to(14.9 * k, 7.6 * k);
    tip.line_to(17.4 * k, 10.0 * k);
    tip.line_to(14.9 * k, 12.4 * k);
    for path in [&rows, &arrow, &tip] {
        p.stroke_path(path, style, color);
    }
}

fn t_border_subtle(ui: &Ui<'_>) -> cpui::Color {
    ui.theme().border
}

fn cell_text(id: ColumnId, tr: &TrackSummary) -> std::sync::Arc<str> {
    match id {
        ColumnId::Cover => "".into(),
        ColumnId::Status => "".into(),
        ColumnId::Title => {
            if tr.missing {
                tr_fmt(Key::MissingSuffix, &[("title", &tr.title_text)]).into()
            } else {
                tr.title_text.clone()
            }
        }
        ColumnId::Artist => tr.artist_text.clone(),
        ColumnId::Album => tr.album_text.clone(),
        ColumnId::Genre => tr.genre_text.clone(),
        ColumnId::Bitrate => tr.bitrate_text.clone().into(),
        ColumnId::SampleRate => match tr.sample_rate {
            Some(r) => format!("{:.1}kHz", r as f64 / 1000.0).into(),
            None => "".into(),
        },
        ColumnId::Duration => tr.duration_text.clone().into(),
        ColumnId::Year => tr.year.map(|y| y.to_string()).unwrap_or_default().into(),
        ColumnId::TrackNo => tr.track_no.map(|n| n.to_string()).unwrap_or_default().into(),
        ColumnId::PlayCount => tr.play_count.to_string().into(),
        ColumnId::AddedAt => format_date_ymd(if tr.date_added > 0 { tr.date_added } else { tr.added_at }).into(),
        ColumnId::DateCreated => format_date_ymd(tr.created_at).into(),
        ColumnId::DateModified => format_date_ymd(tr.modified_at).into(),
        ColumnId::LastPlayed => tr.last_played_at.map(format_date_ymd).unwrap_or_default().into(),
        ColumnId::Path => tr.path.clone().into(),
    }
}

fn format_date_ymd(secs: i64) -> String {
    if secs <= 0 {
        return String::new();
    }
    // 不引入 chrono，用 civil-from-days 算法算年月日
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}



static FRAME_LOG_ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

fn frame_log_state_changed(state: PlaybackState, pos_ms: u64) -> bool {
    thread_local! {
        static LAST: std::cell::Cell<Option<(PlaybackState, u64)>> = const { std::cell::Cell::new(None) };
    }
    LAST.with(|l| {
        let prev = l.get();
        // 状态变化或整秒进度变化时打一行
        let sec = pos_ms / 1000;
        let changed = prev.map(|(ps, pp)| ps != state || pp / 1000 != sec).unwrap_or(true);
        if changed {
            l.set(Some((state, pos_ms)));
        }
        changed
    })
}

fn frame_log_enabled() -> bool {
    *FRAME_LOG_ENABLED.get_or_init(|| std::env::var_os("CPUI_MUSIC_FRAME_LOG").is_some())
}

/// 每 5 秒汇总一次最近窗口内 UI 构建耗时的 p50/p95/max（借鉴 Winc frame_log），排查 CPU 占用用。
fn record_frame_ms(ms: f64) {
    thread_local! {
        static SAMPLES: std::cell::RefCell<Vec<f64>> = const { std::cell::RefCell::new(Vec::new()) };
        static WINDOW_START: std::cell::RefCell<std::time::Instant> = std::cell::RefCell::new(std::time::Instant::now());
    }
    SAMPLES.with(|s| s.borrow_mut().push(ms));
    let elapsed = WINDOW_START.with(|w| w.borrow().elapsed());
    if elapsed >= Duration::from_secs(5) {
        WINDOW_START.with(|w| *w.borrow_mut() = std::time::Instant::now());
        SAMPLES.with(|s| {
            let mut v = s.borrow_mut();
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            if !v.is_empty() {
                let p50 = v[v.len() / 2];
                let p95 = v[((v.len() as f32 * 0.95) as usize).min(v.len() - 1)];
                let max = *v.last().unwrap();
                eprintln!("Cpui Music ui: {} frames/5s, p50={:.2}ms p95={:.2}ms max={:.2}ms", v.len(), p50, p95, max);
            }
            v.clear();
        });
    }
}

// ---------------------------------------------------------------- 对话框状态

/// 标签编辑对话框草稿。
#[derive(Debug, Clone)]
struct TrackEditDraft {
    track_id: i64,
    stem: String,
    /// 打开弹窗时文件里真实读到的标签键（不含后来补的空行），用于判断哪些键被用户删行移除。
    initial_keys: Vec<String>,
    entries: Vec<crate::ports::TagEntry>,
    new_key: String,
    new_value: String,
}

#[derive(Debug, Clone)]
enum Dialog {
    /// 新建或重命名播放列表（新建时可切换普通/智能）。
    PlaylistName { id: Option<i64>, kind: PlaylistKind, name: String },
    /// 智能规则编辑（新建模式与 PlaylistName 内嵌编辑器二选一，编辑已有智能列表走这里）。
    SmartEditor(SmartDraft),
    /// 删除播放列表确认。
    ConfirmDeletePlaylist { id: i64, name: String },
    /// 移除音乐文件夹确认。
    ConfirmRemoveFolder { id: i64, path: String, count: usize },
    /// 编辑曲目文件名与标签。
    EditTrack(TrackEditDraft),
    /// 移入系统废纸篓确认。
    ConfirmTrashFile { id: i64, file_name: String },
}

/// 智能规则编辑草稿。
#[derive(Debug, Clone)]
struct SmartDraft {
    id: Option<i64>,
    name: String,
    match_logic: MatchLogic,
    conditions: Vec<DraftCondition>,
    sort_field: ColumnId,
    sort_dir: Direction,
    limit_enabled: bool,
    limit: u32,
}

#[derive(Debug, Clone)]
struct DraftCondition {
    field: Field,
    op: Op,
    text: String,
    num: i64,
    lo: i64,
    hi: i64,
}

impl DraftCondition {
    fn new(field: Field) -> DraftCondition {
        let op = field.default_op();
        let hi = if field == Field::DurationMs { 180_000 } else { 0 };
        DraftCondition { field, op, text: String::new(), num: 0, lo: 0, hi }
    }

    fn from_condition(c: &Condition) -> DraftCondition {
        let mut d = DraftCondition::new(c.field);
        d.op = c.op;
        match &c.value {
            serde_json::Value::String(s) => d.text = s.clone(),
            serde_json::Value::Number(n) => d.num = n.as_i64().unwrap_or(0),
            serde_json::Value::Array(a) if a.len() == 2 => {
                d.lo = a[0].as_i64().unwrap_or(0);
                d.hi = a[1].as_i64().unwrap_or(0);
            }
            _ => {}
        }
        d
    }

    /// 把草稿值解析为条件；不合法时给出该行的行内错误文案。
    fn to_condition(&self) -> Result<Condition, &'static str> {
        let value = match self.op {
            Op::IsEmpty | Op::IsNotEmpty => serde_json::Value::Null,
            Op::Equals if self.field.is_text() => {
                if self.text.trim().is_empty() {
                    return Err(tr(Key::ErrEnterText));
                }
                serde_json::Value::String(self.text.trim().to_string())
            }
            Op::Contains | Op::NotContains => {
                if self.text.trim().is_empty() {
                    return Err(tr(Key::ErrEnterText));
                }
                serde_json::Value::String(self.text.trim().to_string())
            }
            Op::Equals | Op::Greater | Op::Less => serde_json::Value::from(self.num),
            Op::WithinDays | Op::BeforeDaysAgo => {
                if self.num < 0 {
                    return Err(tr(Key::ErrNegativeDays));
                }
                serde_json::Value::from(self.num)
            }
            Op::InRange => {
                if self.lo > self.hi {
                    return Err(tr(Key::ErrRangeOrder));
                }
                serde_json::json!([self.lo, self.hi])
            }
        };
        Ok(Condition { field: self.field, op: self.op, value })
    }
}

// ---------------------------------------------------------------- 应用

/// 播放模式的状态提示。

/// 列表中的一条展示行（曲目 + 其在播放列表中的下标）。
#[derive(Debug, Clone)]
struct RowView {
    track: TrackSummary,
    index: usize,
}

/// 表头列拖拽负载（用于调整列顺序）。
#[derive(Debug, Clone, Copy)]
struct ColumnDrag {
    id: ColumnId,
}


/// 应用根对象。
pub struct MusicApp<A: AudioPort, L: LibraryPort, C: CoverPort> {
    audio: A,
    library: L,
    covers: C,

    // 播放器状态
    session: Option<PlaySession>,
    current: Option<i64>,
    position_ms: u64,
    duration_ms: u64,
    state: PlaybackState,
    generation: u64,
    playlist_id: Option<i64>,
    selected_row: Option<usize>,
    volume: u8,
    muted: bool,
    repeat: Repeat,
    shuffle: bool,
    /// 引擎里已装载当前曲目（重启恢复后为 false，恢复播放需重新发 Play）。
    loaded_in_engine: bool,
    /// 下一首预载是否已经发送给引擎。
    preloaded: Option<i64>,
    /// 已记播放统计的当前曲目。
    played_recorded: Option<i64>,
    /// 进度条拖动中的值（0..1），松手发 seek。
    seeking: Option<f32>,
    /// 刚发出 seek 时的 `(目标位置, 发出前位置, 时间)`：引擎快照还停在发出前位置时不被旧快照拉回。
    pending_seek: Option<(u64, u64, std::time::Instant)>,
    /// 最近一次记跳过判定的起点（毫秒），用于手动切走时判断阈值。
    play_started_at_ms: Option<u64>,

    // 界面状态
    dialogs: Vec<Dialog>,
    /// 曲目缓存（按 playlist_id 与 index_gen 失效）。
    cached_tracks: Vec<RowView>,
    cached_playlist: Option<i64>,
    cached_index_gen: u64,
    cached_dirty: bool,
    playlists: Vec<PlaylistRow>,
    /// 音乐文件夹与曲目计数，随索引代际刷新，避免每帧查 SQLite。
    folders_cache: Vec<crate::ports::FolderRow>,
    /// 当前曲目元数据，随索引代际或当前曲目变化刷新。
    current_meta: Option<Track>,
    /// 当前曲目封面。
    cover_bitmap: Option<Bitmap>,
    cover_for: Option<i64>,
    cover_requested_key: Option<String>,
    /// 当前歌词。
    lyrics: LyricsDoc,
    lyrics_for: Option<i64>,
    /// 封面提取出的背景基调色（RGB），开启动态取色时铺满整个播放界面。
    bg_seed: Option<[u8; 3]>,
    audio_fatal: Option<String>,
    /// 歌词当前行组下标。
    current_lyric_line: Option<usize>,
    /// 已滚动到的歌词行，避免每帧滚。
    scrolled_lyric_line: Option<usize>,
    /// 启动后尚未应用主题（首帧应用）。
    theme_applied: bool,
    /// 左侧/右侧分栏宽度。
    ui_settings: UiSettings,
    /// 待处理提示（toast），保存到下一帧显示。
    pending_toasts: Vec<String>,
    /// 正在提示的 toast 文本（用于测试读取）。
    last_toast: Option<String>,
    /// 扫描进度。
    scan_progress: Option<(usize, usize)>,
    /// 初始加载完成（用于恢复会话）。
    restored: bool,
    /// 是否需要把列表滚动到当前曲目。
    scroll_to_current: bool,
    /// 是否已把 Waker 注入各端口。
    wakers_installed: bool,
    /// 会话/布局有未落盘的改动与上次写入时间（500ms 去抖）。
    session_dirty: bool,
    session_dirty_since: Option<std::time::Instant>,
    /// 本帧左栏各行矩形 `(playlist_id, rect)`，用于 Finder 文件拖放落点与放置提示。
    sidebar_row_rects: Vec<(i64, cpui::Rect)>,
    /// 本帧检测到的文件拖入目标普通列表 id（用于渲染放置提示）。
    file_drop_target: Option<i64>,
    current_missing_toasted: bool,
    header_col_drop: Option<(ColumnId, ColumnId)>,
    /// 正在按住调宽的手柄状态：`(列 id, 按下时指针 x, 按下时的设定宽度)`。
    col_resize_drag: Option<(ColumnId, f32, f32)>,
    /// 本次拖拽按下那一刻的可见列渲染宽度快照，拖动全程以它为基准计算避免累积误差。
    col_resize_base: Vec<ColumnSpec>,
    /// 当前有曲目行拖拽悬停在其上的普通列表 id（跨列表拖曲目高亮）。
    track_drag_over: Option<i64>,
    /// 列表缩略图缓存与已请求封面键（键里带 updated_at，标签变更后自动失效重取）。
    thumb_cache: std::collections::HashMap<i64, Bitmap>,
    thumb_requested: std::collections::HashMap<i64, String>,
    /// 已应用到 ui 的主题状态：(外观模式, 背景基调色, 深/浅模式实际生效值)。
    applied_theme_state: Option<(ThemeMode, Option<[u8; 3]>, bool)>,
    /// 上次应用到窗口标题与设置的界面语言。
    applied_language: Language,
    /// 原生菜单事件接收端（真实运行环境注入）。
    native_menu_rx: Option<std::sync::mpsc::Receiver<NativeMenuEvent>>,
    native_menu_tx: Option<std::sync::mpsc::Sender<NativeMenuEvent>>,
    native_menu_installed: bool,
    /// 当前列表矩形（判断指针是否悬停/滚动发生在列表内）。
    track_list_rect: Option<cpui::Rect>,
    /// 搜索词（trim 后）：非空即处于全库搜索态，中栏显示搜索结果；清空即回到 `playlist_id`。
    search_query: String,
    /// 搜索框编辑缓冲；与 search_query 比较判断是否变化以即时刷新结果。
    search_input: String,
    /// ⌘F / 原生菜单请求聚焦搜索框，下一帧输入框构建后执行 ui.focus 并清零。
    focus_search_requested: bool,
    /// 搜索浮层是否展开；关闭时同步清空搜索词，中栏立刻回到原歌单。
    search_panel_open: bool,
    /// 上次查询缓存所用的搜索词（trim 后），用于判断搜索态或关键词是否变化以失效缓存。
    cached_search_key: String,
    /// 设置主视图（从 macOS 菜单 ⌘, 进入）：左侧导航 + 右侧分组内容。
    show_settings: bool,
    settings_tab: SettingsTab,
    /// 独立设置窗口当前是否打开（按 runner 的 is_window_open 同步）。
    settings_win_open: bool,
    close_settings_flag_only: bool,
    origin_playlist: Option<i64>,
    /// 新建播放列表对话框内嵌智能规则编辑草稿（切到智能类型时编辑）。
    new_playlist_smart_draft: SmartDraft,
}

impl<A: AudioPort, L: LibraryPort, C: CoverPort> MusicApp<A, L, C> {
    /// 用三个端口构造应用；`ui_settings` 从持久化读取（默认 220/340）。
    pub fn new(audio: A, library: L, covers: C) -> Self {
        let ui_settings = UiSettings::default();
        let app = MusicApp {
            audio,
            library,
            covers,
            session: None,
            current: None,
            position_ms: 0,
            duration_ms: 0,
            state: PlaybackState::Stopped,
            generation: 0,
            playlist_id: None,
            selected_row: None,
            volume: 80,
            muted: false,
            repeat: Repeat::Off,
            shuffle: false,
            loaded_in_engine: false,
            preloaded: None,
            played_recorded: None,
            seeking: None,
            pending_seek: None,
            play_started_at_ms: None,
            dialogs: Vec::new(),
            cached_tracks: Vec::new(),
            cached_playlist: None,
            cached_index_gen: u64::MAX,
            cached_dirty: true,
            playlists: Vec::new(),
            folders_cache: Vec::new(),
            current_meta: None,
            cover_bitmap: None,
            cover_for: None,
            cover_requested_key: None,
            lyrics: LyricsDoc::Empty,
            lyrics_for: None,
            bg_seed: None,
            audio_fatal: None,
            current_lyric_line: None,
            scrolled_lyric_line: None,
            theme_applied: false,
            ui_settings,
            pending_toasts: Vec::new(),
            last_toast: None,
            scan_progress: None,
            restored: false,
            scroll_to_current: false,
            wakers_installed: false,
            session_dirty: false,
            session_dirty_since: None,
            sidebar_row_rects: Vec::new(),
            file_drop_target: None,
            current_missing_toasted: false,
            header_col_drop: None,
            col_resize_drag: None,
            col_resize_base: Vec::new(),
            track_drag_over: None,
            thumb_cache: std::collections::HashMap::new(),
            thumb_requested: std::collections::HashMap::new(),
            applied_theme_state: None,
            applied_language: Language::default(),
            native_menu_rx: None,
            native_menu_tx: None,
            native_menu_installed: false,
            track_list_rect: None,
            search_query: String::new(),
            search_input: String::new(),
            focus_search_requested: false,
            search_panel_open: false,
            cached_search_key: String::new(),
            show_settings: false,
            settings_tab: SettingsTab::General,
            settings_win_open: false,
            close_settings_flag_only: false,
            origin_playlist: None,
            new_playlist_smart_draft: draft_from_rule(None, "", &Rule::default()),
        };
        app
    }

    /// 注入原生菜单事件通道（main 在启动 cpui 前调用）。
    pub fn attach_native_menu(&mut self, tx: std::sync::mpsc::Sender<NativeMenuEvent>, rx: std::sync::mpsc::Receiver<NativeMenuEvent>) {
        self.native_menu_tx = Some(tx);
        self.native_menu_rx = Some(rx);
    }

    fn handle_native_menu_events(&mut self, ui: &mut Ui<'_>) {
        let mut events = Vec::new();
        if let Some(rx) = self.native_menu_rx.as_ref() {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }
        for ev in events {
            match ev {
                NativeMenuEvent::OpenSettings => {
                    self.request_settings_open(ui);
                }
                NativeMenuEvent::FocusSearch => self.request_search_focus(),
                NativeMenuEvent::TogglePlay => self.toggle_play_pause(),
                NativeMenuEvent::NextTrack => self.next_track(),
                NativeMenuEvent::PrevTrack => self.prev_track(),
                NativeMenuEvent::TogglePlayMode => self.cycle_play_mode(),
                NativeMenuEvent::Rescan => {
                    let r = self.library.rescan();
                    if self.report(r).is_some() {
                        self.cached_dirty = true;
                        self.toast(tr(Key::ToastRescanning));
                    }
                }
            }
        }
        let _ = ui;
    }

    /// 启动时恢复会话（左栏选中、队列、位置、音量、模式）。
    fn restore_session(&mut self) {
        if self.restored {
            return;
        }
        self.restored = true;
        self.ui_settings = self.library.load_ui();
        self.ui_settings.sanitize_columns();
        let Some(s) = self.library.load_session() else { return };
        self.volume = s.volume.min(100);
        self.muted = s.muted;
        self.shuffle = s.shuffle;
        self.repeat = s.repeat;
        // 过滤掉已删除的曲目
        let mut queue = Vec::new();
        let mut play_order = Vec::new();
        let mut map: Vec<Option<usize>> = vec![None; s.queue.len()];
        for (old_i, tid) in s.queue.iter().enumerate() {
            if self.library.track(*tid).is_some() {
                map[old_i] = Some(queue.len());
                queue.push(*tid);
            }
        }
        if queue.is_empty() {
            return;
        }
        for old in &s.play_order {
            if let Some(Some(new_i)) = map.get(*old) {
                play_order.push(*new_i);
            }
        }
        // 补齐 play_order 中缺失的索引（比如旧顺序损坏）
        for i in 0..queue.len() {
            if !play_order.contains(&i) {
                play_order.push(i);
            }
        }
        let cursor = s.cursor.min(play_order.len().saturating_sub(1));
        let cur_idx = play_order[cursor];
        let current = queue[cur_idx];
        self.session = Some(PlaySession { queue, cursor, play_order, shuffle: self.shuffle, repeat: self.repeat });
        self.origin_playlist = s.playlist_id;
        if let Some(bp) = s.browse_playlist_id { self.playlist_id = Some(bp); }
        self.current = Some(current);
        self.position_ms = s.position_ms;
        self.duration_ms = self.library.track(current).map(|t| t.duration_ms as u64).unwrap_or(0);
        self.state = PlaybackState::Paused;
        self.loaded_in_engine = false;
        self.position_ms = self.position_ms.min(self.duration_ms);
        self.ensure_cover_for(current);
        self.ensure_lyrics_for(current);
        // 选中列表
        let playlists = self.library.playlists();
        if let Some(pid) = s.browse_playlist_id.or(s.playlist_id) {
            if playlists.iter().any(|p| p.playlist.id == pid) {
                self.playlist_id = Some(pid);
            }
        }
    }
}

// 公开的关键行为接口（测试与实现共用）

impl<A: AudioPort, L: LibraryPort, C: CoverPort> MusicApp<A, L, C> {
    /// 当前显示列表的 id。
    pub fn current_playlist_id(&self) -> Option<i64> {
        self.playlist_id
    }

    /// 测试用：立即持久化会话并返回保存结果。
    pub fn persist_for_test(&mut self) -> Option<crate::session::Session> {
        self.persist_session();
        self.library.load_session()
    }

    /// 测试用：当前播放位置。
    pub fn position_ms_for_test(&self) -> u64 {
        self.position_ms
    }

    /// 最近一次用户可见的提示。
    pub fn last_toast(&self) -> Option<&str> {
        self.last_toast.as_deref()
    }

    /// 当前强调色。
    pub fn accent(&self) -> Option<[u8; 3]> {
        self.bg_seed
    }

    /// 以路径方式添加音乐文件夹（系统文件夹选择框的结果也走这里）。
    pub fn add_folder(&mut self, path: &std::path::Path) {
        match self.library.add_folder(path) {
            Ok(()) => {
                self.cached_dirty = true;
                self.toast(tr(Key::ToastFolderAdded));
            }
            Err(e) => self.toast(e),
        }
    }

    fn playlist_row(&self, pid: i64) -> Option<&PlaylistRow> {
        self.playlists.iter().find(|p| p.playlist.id == pid)
    }

    /// 库写操作失败统一转成轻量提示，不让错误静默消失。
    fn report<T>(&mut self, r: Result<T, String>) -> Option<T> {
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                self.toast(tr_fmt(Key::ToastOpFailed, &[("e", &e)]));
                None
            }
        }
    }

    fn mark_session_dirty(&mut self) {
        if !self.session_dirty {
            self.session_dirty = true;
            self.session_dirty_since = Some(std::time::Instant::now());
        }
    }

    fn toast(&mut self, text: impl Into<String>) {
        let t = text.into();
        self.last_toast = Some(t.clone());
        self.pending_toasts.push(t);
    }

    fn refresh_cache(&mut self) {
        self.scan_progress = self.library.scanning_progress();
        let cur_gen = self.library.index_gen();
        let search_key = if self.is_searching() {
            self.search_query.trim().to_string()
        } else {
            String::new()
        };
        let search_changed = self.cached_search_key != search_key;
        let playlist_changed = !self.is_searching() && self.cached_playlist != self.playlist_id;
        if !self.cached_dirty && self.cached_index_gen == cur_gen && !playlist_changed && !search_changed {
            return;
        }
        self.cached_index_gen = cur_gen;
        self.cached_dirty = false;
        self.playlists = self.library.playlists();
        self.folders_cache = self.library.folders();
        // 没有选中列表时默认选第一个
        if self.playlist_id.is_none() || !self.playlists.iter().any(|p| Some(p.playlist.id) == self.playlist_id) {
            self.playlist_id = self.playlists.first().map(|p| p.playlist.id);
        }
        self.cached_playlist = self.playlist_id;
        self.cached_search_key = search_key.clone();
        self.cached_tracks.clear();
        if self.is_searching() {
            let tracks = self.library.search_tracks(&search_key, self.ui_settings.sort);
            self.cached_tracks = tracks.into_iter().enumerate().map(|(index, track)| RowView { track, index }).collect();
        } else if let Some(pid) = self.playlist_id {
            if let Some(row) = self.playlists.iter().find(|p| p.playlist.id == pid) {
                let tracks = self.library.playlist_tracks(&row.playlist, self.ui_settings.sort);
                self.cached_tracks = tracks.into_iter().enumerate().map(|(index, track)| RowView { track, index }).collect();
            }
        }
        // 当前曲目元数据刷新：文件被删除时提示一次（正在播的让它继续播完），标签变化则刷新信息/歌词/封面
        let current_meta = self.current.and_then(|id| self.library.track(id));
        self.current_meta = current_meta.clone();
        if let Some(id) = self.current {
            if let Some(t) = &current_meta {
                if self.state == PlaybackState::Stopped {
                    self.duration_ms = t.duration_ms.max(0) as u64;
                }
                if t.missing && !self.current_missing_toasted {
                    self.toast(tr_fmt(Key::ToastFileRemoved, &[("file_name", &t.file_name)]));
                }
                self.current_missing_toasted = t.missing;
                let new_key = self.library.cover_key(&t);
                if self.cover_requested_key.as_ref().is_some_and(|k| *k != new_key) {
                    self.cover_for = None;
                    self.cover_requested_key = None;
                    self.ensure_cover_for(id);
                    self.lyrics_for = None;
                    self.ensure_lyrics_for(id);
                }
            }
        }
    }

    // ------------------------------------------------------------ 搜索

    /// 搜索态只看有效词（trim 后非空）；清空词与退出搜索是同一件事。
    fn is_searching(&self) -> bool {
        !self.search_query.trim().is_empty()
    }

    /// 只收起搜索输入浮层，保留搜索词与搜索结果：点结果播放/连播多首时不退出搜索。
    fn collapse_search_input(&mut self, ui: &mut Ui<'_>) {
        if self.search_panel_open {
            self.search_panel_open = false;
            self.focus_search_requested = false;
            ui.clear_focus();
        }
    }

    /// 清空搜索词并关闭浮层，回到原歌单（Esc、点状态条 ×、点左栏歌单走这里）。
    fn clear_search(&mut self, ui: &mut Ui<'_>) {
        let had_query = self.is_searching();
        self.search_input.clear();
        self.search_query.clear();
        self.search_panel_open = false;
        self.focus_search_requested = false;
        if had_query {
            self.selected_row = None;
            self.cached_dirty = true;
        }
        ui.clear_focus();
    }

    /// 在中栏曲目列表表头下方居中弹出搜索浮层；关闭（Esc / 点外部 / ×）即清空并收起。
    fn search_panel_overlay(&mut self, ui: &mut Ui<'_>) {
        if !self.search_panel_open {
            return;
        }
        let t = ui.theme();
        // 浮层放在中栏曲目列表顶部正上方居中：中栏横向范围 [221, win_w - 341]（扣掉左栏 220+1 与右栏 340+1）
        // 纵向放在 44px 顶栏 + 44px 表头下方，不遮表头排序按钮，视线离搜索结果最近
        let (win_w, _) = ui.window_size();
        let panel_w = 440.0_f32.min((win_w - 560.0).max(320.0));
        let panel_h = 54.0_f32;
        let mid_center_x = (221.0 + (win_w - 341.0)) / 2.0;
        let panel_x = mid_center_x - panel_w / 2.0;
        let panel_y = 97.0_f32;
        let panel_rect = cpui::Rect::new(panel_x, panel_y, panel_w, panel_h);

        let mut clear_clicked = false;
        ui.overlay(cpui::Place::At(panel_rect.x, panel_rect.y))
            .w(panel_w)
            .p(8)
            .bg(t.surface)
            .border(1, t.border)
            .rounded(t.radius_lg)
            .shadow(16, 4, t.shadow)
            .children(|ui| {
                ui.row().w_fill().items_center().gap(4).children(|ui| {
                    let input = ui
                        .text_input(&mut self.search_input)
                        .icon(IconName::Search)
                        .placeholder(tr(Key::SearchPlaceholder))
                        .aria_label(tr(Key::SearchAria))
                        .autofocus()
                        .w_fill();
                    let r = input.response();
                    if self.focus_search_requested {
                        ui.focus(&r);
                        self.focus_search_requested = false;
                    }
                    if ui
                        .button(tr(Key::ClearSearch))
                        .icon(IconName::Close)
                        .ghost()
                        .small()
                        .icon_only()
                        .aria_label(tr(Key::ClearSearch))
                        .tooltip(tr(Key::ClearSearch))
                        .clicked()
                    {
                        clear_clicked = true;
                    }
                });
            });

        if clear_clicked {
            // × 按钮：有词时彻底清空退出搜索，空词时只收起输入框
            if self.is_searching() {
                self.clear_search(ui);
            } else {
                self.collapse_search_input(ui);
            }
            return;
        }
        // 输入同步驱动全库搜索
        if self.search_input.trim() != self.search_query.trim() {
            self.search_query = self.search_input.trim().to_string();
            self.selected_row = None;
            self.cached_dirty = true;
            self.refresh_cache();
        }

        // Esc 在输入框中：收起浮层保留搜索结果（方便继续改词或点歌）；若想在无输入框时退出搜索走 × / 左栏歌单
        if self.dialogs.is_empty() && !self.show_settings {
            if ui.key_pressed(cpui::Key::Escape) {
                self.collapse_search_input(ui);
                return;
            }
        }
        // 点击面板外部：
        // - 点中栏列表区域（曲目行/表头）：只收起输入框保留搜索结果，方便连点、连播多首；
        // - 点左栏（歌单或空白）：收起输入框（若点在歌单上，左栏点击逻辑会自行清空搜索切过去）；
        // - 点右栏封面/歌词或底部播放条：只收起输入框保留搜索。
        let inp = ui.input();
        if inp.pressed || inp.secondary {
            if let Some((px, py)) = ui.pointer() {
                let in_top_bar = px < 220.0 && py >= 0.0 && py <= 45.0;
                if !panel_rect.contains(px, py) && !in_top_bar {
                    self.collapse_search_input(ui);
                }
            }
        }
    }

    fn request_search_focus(&mut self) {
        // 设置小窗打开时主窗口可能被遮住，先关掉设置让焦点落在搜索框上
        self.show_settings = false;
        self.search_panel_open = true;
        self.focus_search_requested = true;
    }

    /// 搜索结果双击 / 右键播放：以当前搜索结果顺序与排序快照为队列播放。
    /// `origin_playlist` 记为内置媒体库，保证「双击底栏回到正在播放」能找到来源。
    fn play_search_results(&mut self, start_index: usize) {
        let queue: Vec<i64> = self.cached_tracks.iter().map(|r| r.track.id).collect();
        if queue.is_empty() || start_index >= queue.len() {
            return;
        }
        let mut rng = rand::rng();
        let Some(session) = PlaySession::new(queue, start_index, self.shuffle, self.repeat, &mut rng) else { return };
        self.session = Some(session);
        self.origin_playlist = Some(library::BUILTIN_LIBRARY_PLAYLIST_ID);
        self.mark_session_dirty();
        self.start_current(0, true);
    }

    /// 开始播放一个播放列表（普通或智能）：取其曲目顺序为队列快照。
    fn play_playlist(&mut self, pid: i64, start_index: usize) {
        let row = self.playlist_row(pid).cloned().or_else(|| self.library.playlists().into_iter().find(|p| p.playlist.id == pid));
        let Some(row) = row else { return };
        let queue: Vec<i64> = self.library.playlist_track_ids(&row.playlist, self.ui_settings.sort);
        if queue.is_empty() {
            return;
        }
        let mut rng = rand::rng();
        let Some(session) = PlaySession::new(queue, start_index, self.shuffle, self.repeat, &mut rng) else { return };
        self.session = Some(session);
        self.playlist_id = Some(pid);
        self.origin_playlist = Some(pid);
        self.cached_dirty = true;
        self.start_current(0, true);
    }

    /// 从当前会话游标处的曲目开始播放。`record_skip` 表示这是手动切歌/重开（要算跳过统计）。
    fn start_current(&mut self, start_ms: u64, record_skip: bool) {
        let Some(track_id) = self.session.as_ref().and_then(|s| s.current()) else { return };
        let session_next = self.session.as_ref().and_then(|s| s.next_track());
        let Some(track) = self.library.track(track_id) else {
            self.on_failed(track_id);
            return;
        };
        if record_skip {
            self.maybe_record_skip();
        }
        self.begin_engine_play(&track, session_next, start_ms);
    }

    /// 统一的「向引擎发 Play 并更新当前曲目状态」：手动切歌、单曲重播、恢复后播放、失败后前进都走这里。
    fn begin_engine_play(&mut self, track: &Track, session_next: Option<i64>, start_ms: u64) {
        self.generation += 1;
        self.pending_seek = None;
        let generation = self.generation;
        let cur_ref = TrackRef { id: track.id, path: PathBuf::from(&track.path), duration_ms: track.duration_ms.max(0) as u64 };
        let next_ref = session_next
            .and_then(|id| self.library.track(id))
            .filter(|t| !t.missing)
            .map(|t| TrackRef { id: t.id, path: PathBuf::from(&t.path), duration_ms: t.duration_ms.max(0) as u64 });
        self.preloaded = next_ref.as_ref().map(|t| t.id);
        self.current = Some(track.id);
        self.duration_ms = cur_ref.duration_ms;
        self.position_ms = start_ms.min(self.duration_ms);
        self.played_recorded = None;
        self.play_started_at_ms = None;
        self.state = PlaybackState::Playing;
        self.loaded_in_engine = true;
        self.audio.send(EngineCommand::Play {
            generation,
            current: cur_ref,
            next: next_ref,
            start: Duration::from_millis(self.position_ms),
        });
        self.ensure_cover_for(track.id);
        self.ensure_lyrics_for(track.id);
        self.selected_row = self.cached_tracks.iter().position(|r| r.track.id == track.id).or(self.selected_row);
        self.mark_session_dirty();
    }

    /// 手动切走或停止时，若当前曲播放不足一半且至少 3 秒记一次跳过（seek 用起点偏移，不受进度条拖动影响）。
    fn maybe_record_skip(&mut self) {
        if self.state != PlaybackState::Playing {
            return;
        }
        let (Some(id), Some(started)) = (self.current, self.play_started_at_ms) else { return };
        let elapsed = self.position_ms.saturating_sub(started);
        if self.duration_ms > 0 && elapsed >= 3000 && elapsed * 2 < self.duration_ms {
            let r = self.library.record_skip(id);
            r.ok();
            self.cached_dirty = true;
        }
        self.play_started_at_ms = None;
    }

    /// 引擎报告无法播放：提示文件名并自动前进到下一首可播曲目。
    fn on_failed(&mut self, track_id: i64) {
        let name = self.library.track(track_id).map(|t| t.file_name).unwrap_or_else(|| tr(Key::UnknownTrack).to_string());
        self.toast(tr_fmt(Key::ToastPlayFailed, &[("name", &name)]));
        self.advance_after_failure();
    }

    fn advance_after_failure(&mut self) {
        let Some(session) = &mut self.session else { return };
        // 最多尝试 queue.len() 次，保证耗尽时一定会停，不依赖外部循环
        let max_tries = session.queue.len();
        for _ in 0..max_tries {
            let Some(session) = &mut self.session else { return };
            let adv = session.advance_after_failure(&mut rand::rng());
            match adv {
                Advance::Stop => break,
                Advance::Play { current, next } => {
                    let playable = self.library.track(current).filter(|t| !t.missing);
                    match playable {
                        Some(track) => {
                            self.begin_engine_play(&track, next, 0);
                            return;
                        }
                        None => {
                            let name = self.library.track(current).map(|t| t.file_name).unwrap_or_default();
                            self.toast(tr_fmt(Key::ToastPlayFailed, &[("name", &name)]));
                        }
                    }
                }
                Advance::Restart { current } => {
                    if let Some(track) = self.library.track(current).filter(|t| !t.missing) {
                        let next = self.session.as_ref().and_then(|s| s.next_track());
                        self.begin_engine_play(&track, next, 0);
                        return;
                    }
                }
            }
        }
        self.state = PlaybackState::Stopped;
        self.loaded_in_engine = false;
        self.position_ms = 0;
        self.audio.send(EngineCommand::Stop);
        self.toast(tr(Key::ToastNoPlayable));
        self.mark_session_dirty();
    }

    fn ensure_cover_for(&mut self, track_id: i64) {
        if self.cover_for == Some(track_id) {
            return;
        }
        self.cover_for = Some(track_id);
        self.cover_bitmap = None;
        // 切换曲目时暂不清空 bg_seed：保留上一曲的封面背景色直到新封面解析完成，避免中间闪回默认底色
        self.cover_requested_key = None;
        if let Some(t) = self.library.track(track_id).filter(|t| !t.missing) {
            let key = self.library.cover_key(&t);
            self.cover_requested_key = Some(key.clone());
            self.covers.request(track_id, key, PathBuf::from(&t.path));
        } else {
            self.bg_seed = None;
        }
    }

    fn ensure_lyrics_for(&mut self, track_id: i64) {
        if self.lyrics_for == Some(track_id) {
            return;
        }
        self.lyrics_for = Some(track_id);
        self.lyrics = match self.library.track(track_id) {
            Some(t) => self.library.load_lyrics(&t),
            None => LyricsDoc::Empty,
        };
        self.current_lyric_line = None;
        self.scrolled_lyric_line = None;
        self.sync_lyric_line();
    }

    /// 取回封面结果、更新主色与歌词行。
    fn poll_background(&mut self) {
        // 索引版本变化时刷新左栏计数与当前列表；若当前播放曲目封面键变了（如换了封面文件）也重新请求
        for (track_id, bmp) in self.covers.poll() {
            if self.cover_for != Some(track_id) {
                continue; // 旧曲目的结果丢弃
            }
            if let Some(b) = &bmp {
                let (w, h) = b.size();
                self.bg_seed = if self.ui_settings.dynamic_accent {
                    media::extract_background_color(b.rgba(), w, h)
                } else {
                    None
                };
            } else {
                self.bg_seed = None;
            }
            self.cover_bitmap = bmp;
        }

        // 列表缩略图回填（缓存由 track_list 按可见行裁剪）
        for (track_id, bmp) in self.covers.poll_thumbs() {
            if let Some(b) = bmp {
                self.thumb_cache.insert(track_id, b);
            }
        }

        let (ended, failed) = self.audio.take_events();
        for (id, _reason) in failed {
            if self.current == Some(id) {
                self.on_failed(id);
                return;
            }
        }
        for id in ended {
            if self.current == Some(id) && self.loaded_in_engine {
                self.on_natural_end(id);
            }
        }

        let snap: EngineSnapshot = self.audio.snapshot();
        if let Some(fatal) = &snap.fatal {
            if self.audio_fatal.as_ref() != Some(fatal) {
                self.toast(fatal.clone());
            }
            self.audio_fatal = Some(fatal.clone());
            if self.state == PlaybackState::Playing {
                self.state = PlaybackState::Stopped;
                self.loaded_in_engine = false;
            }
        }
        // 引擎快照只在 generation 匹配（非恢复态）或尚未开始任何播放时同步进度/状态；
        // 恢复出的暂停会话尚未装载进引擎，不能被引擎的空闲快照覆盖成 00:00。
        if self.loaded_in_engine && snap.generation == self.generation {
            if self.state == PlaybackState::Playing && self.seeking.is_none() {
                // seek 刚发出时引擎快照还停在发出前的位置：等快照离开旧位置（或超时）前不覆盖，进度条才不会先缩回去再跳回来
                let stale_after_seek = self.pending_seek.is_some_and(|(target, from, at)| {
                    target != from && snap.position_ms.abs_diff(from) <= 50 && at.elapsed() < Duration::from_millis(1000)
                });
                if !stale_after_seek {
                    self.pending_seek = None;
                    self.position_ms = snap.position_ms.min(self.duration_ms);
                }
            }
            // 引擎 fatal 时不强行改动用户状态
        }

        self.sync_lyric_line();
        // 首次观察到 Playing 且当前曲未记统计：记播放次数
        if self.state == PlaybackState::Playing && self.loaded_in_engine && self.played_recorded != self.current {
            if let Some(id) = self.current {
                self.played_recorded = Some(id);
                self.play_started_at_ms = Some(self.position_ms);
                let _ = self.library.record_play(id);
                self.cached_dirty = true;
            }
        }
    }

    /// 自然结束当前曲目：按会话状态机前进；预载曲目已在引擎播放时只需补预载再下一首。
    fn on_natural_end(&mut self, ended_id: i64) {
        let Some(session) = &mut self.session else { return };
        if session.current() != Some(ended_id) {
            return;
        }
        match session.on_natural_end(&mut rand::rng()) {
            Advance::Stop => {
                self.state = PlaybackState::Stopped;
                self.position_ms = self.duration_ms;
                self.preloaded = None;
                self.loaded_in_engine = false;
                self.mark_session_dirty();
            }
            Advance::Restart { current } => {
                if let Some(t) = self.library.track(current).filter(|t| !t.missing) {
                    let next = self.session.as_ref().and_then(|s| s.next_track());
                    self.begin_engine_play(&t, next, 0);
                } else {
                    self.advance_after_failure();
                }
            }
            Advance::Play { current, next } => {
                let Some(t) = self.library.track(current).filter(|t| !t.missing) else {
                    self.advance_after_failure();
                    return;
                };
                if self.preloaded != Some(current) {
                    // 预载曲目当时未能入引擎（例如已缺失），无缝衔接不成立，改为显式 Play
                    self.begin_engine_play(&t, next, 0);
                    return;
                }
                self.current = Some(current);
                self.duration_ms = t.duration_ms.max(0) as u64;
                self.position_ms = 0;
                self.pending_seek = None;
                self.played_recorded = None;
                self.play_started_at_ms = None;
                self.state = PlaybackState::Playing;
                self.loaded_in_engine = true;
                self.preloaded = next;
                // 预载的下一首已在无缝播放；把再下一首追加到引擎队列尾部（只预载非缺失曲目）
                if let Some(next_track) = next.and_then(|id| self.library.track(id)).filter(|t| !t.missing) {
                    let generation = self.generation;
                    self.audio.send(EngineCommand::Enqueue {
                        generation,
                        next: TrackRef {
                            id: next_track.id,
                            path: PathBuf::from(&next_track.path),
                            duration_ms: next_track.duration_ms.max(0) as u64,
                        },
                    });
                }
                self.ensure_cover_for(current);
                self.ensure_lyrics_for(current);
                self.selected_row = self.cached_tracks.iter().position(|r| r.track.id == current).or(self.selected_row);
                // 自动切歌后仅当当前曲不在视口内时最小滚动到可见（类似 scrollIntoView），不强制置顶
                self.scroll_to_current = true;
                self.mark_session_dirty();
            }
        }
    }

    fn sync_lyric_line(&mut self) {
        if let LyricsDoc::Timed { lines } = &self.lyrics {
            let pos = self.position_ms;
            self.current_lyric_line = lines.iter().rposition(|l| l.time_ms <= pos);
        } else {
            self.current_lyric_line = None;
        }
    }

    /// 用户点播放/暂停按钮。
    fn toggle_play_pause(&mut self) {
        match self.state {
            PlaybackState::Playing => {
                self.audio.send(EngineCommand::Pause);
                self.state = PlaybackState::Paused;
                self.mark_session_dirty();
            }
            PlaybackState::Paused => {
                if !self.loaded_in_engine {
                    // 重启恢复或队列末尾停止后：未装载到引擎，从当前位置起播
                    let pos = if self.position_ms >= self.duration_ms && self.duration_ms > 0 { 0 } else { self.position_ms };
                    self.start_current(pos, false);
                } else {
                    self.audio.send(EngineCommand::Resume);
                    self.state = PlaybackState::Playing;
                }
                self.mark_session_dirty();
            }
            PlaybackState::Stopped => {
                if self.session.is_some() {
                    let pos = if self.position_ms > 0 && self.position_ms < self.duration_ms { self.position_ms } else { 0 };
                    self.start_current(pos, false);
                }
            }
        }
    }

    fn stop(&mut self) {
        self.maybe_record_skip();
        self.audio.send(EngineCommand::Stop);
        self.state = PlaybackState::Stopped;
        self.loaded_in_engine = false;
        self.position_ms = 0;
        self.pending_seek = None;
        self.preloaded = None;
        self.mark_session_dirty();
    }

    fn next_track(&mut self) {
        let Some(session) = &mut self.session else { return };
        match session.manual_next(&mut rand::rng()) {
            Advance::Play { .. } | Advance::Restart { .. } => self.start_current(0, true),
            Advance::Stop => {}
        }
    }

    fn prev_track(&mut self) {
        if let Some(session) = &mut self.session {
            session.manual_prev();
            self.start_current(0, true);
        }
    }

    fn seek_to(&mut self, ms: u64) {
        let target = ms.min(self.duration_ms);
        let from = self.position_ms;
        self.position_ms = target;
        if self.loaded_in_engine && self.state != PlaybackState::Stopped {
            self.pending_seek = Some((target, from, std::time::Instant::now()));
            self.audio.send(EngineCommand::Seek(Duration::from_millis(target)));
        }
        self.sync_lyric_line();
        self.mark_session_dirty();
    }

    fn set_volume(&mut self, v: u8) {
        self.volume = v.min(100);
        self.audio.send(EngineCommand::SetVolume(gain_for_volume(self.volume, self.muted)));
        self.mark_session_dirty();
    }

    fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        self.audio.send(EngineCommand::SetVolume(gain_for_volume(self.volume, self.muted)));
        self.mark_session_dirty();
    }

    /// 当前播放模式（融合循环与随机后的四态之一）。
    pub fn play_mode(&self) -> PlayMode {
        PlayMode::from_flags(self.repeat, self.shuffle)
    }

    pub fn set_play_mode(&mut self, mode: PlayMode) {
        let (repeat, shuffle) = mode.flags();
        self.repeat = repeat;
        self.shuffle = shuffle;
        if let Some(session) = &mut self.session {
            session.set_play_mode(mode, &mut rand::rng());
        }
        self.mark_session_dirty();
    }

    fn cycle_play_mode(&mut self) {
        self.set_play_mode(self.play_mode().next());
    }

    /// 每帧同步外观模式与动态背景色：只在模式、背景色或实际深浅色变化时调一次 `set_themes`/`set_appearance`。
    /// 语言切换后立即应用到当前窗口：更新框架文案、窗口标题，并让缓存曲目行按新语言重新生成。
    fn sync_language_ui(&mut self, ui: &mut Ui<'_>) {
        let lang = self.ui_settings.language;
        if self.applied_language != lang {
            self.applied_language = lang;
            i18n::set_language(lang);
            ui.set_locale(lang.locale());
            self.cached_dirty = true;
        }
        if ui.window() == Window::named(WINDOW_SETTINGS_NAME) {
            ui.set_title(tr(Key::Settings));
        } else {
            ui.set_title(crate::APP_NAME);
        }
    }

    fn sync_theme(&mut self, ui: &mut Ui<'_>) {
        let mode = self.ui_settings.theme_mode;
        let prev_dark = self.applied_theme_state.map(|(_, _, d)| d);
        let dark_now = match mode {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            ThemeMode::Auto => prev_dark.unwrap_or(ui.theme().is_dark()),
        };
        let desired = (mode, self.bg_seed, dark_now);
        if self.applied_theme_state != Some(desired) {
            ui.set_appearance(appearance_for(mode));
            ui.set_themes(theme_for(false, self.bg_seed), theme_for(true, self.bg_seed));
            self.applied_theme_state = Some(desired);
        }
    }

    /// 打开独立设置小窗口（已打开则聚焦置顶）。主窗口内快捷键/原生菜单共用。
    fn request_settings_open(&mut self, ui: &mut Ui<'_>) {
        self.close_settings_flag_only = false;
        self.show_settings = true;
        self.settings_win_open = true;
        if ui.window() == Window::MAIN {
            ui.open_window(Window::named(WINDOW_SETTINGS_NAME), settings_window_options());
        }
    }


    /// 双击底部播放栏空白区：回到正在播放的歌单，并滚动到当前曲目可见。
    fn jump_to_now_playing(&mut self) {
        let Some(track_id) = self.current else { return };
        let source_pid = self.session_origin_playlist().unwrap_or_else(|| self.playlist_id.unwrap_or(library::BUILTIN_LIBRARY_PLAYLIST_ID));
        let exists = self.playlists.iter().any(|p| p.playlist.id == source_pid)
            || self.library.playlists().iter().any(|p| p.playlist.id == source_pid);
        let target_pid = if exists { source_pid } else { library::BUILTIN_LIBRARY_PLAYLIST_ID };
        if self.playlist_id != Some(target_pid) {
            self.playlist_id = Some(target_pid);
            self.cached_dirty = true;
            self.refresh_cache();
        }
        // 播放队列基于当时的快照；若排序后当前曲不在列表里（如已移除），仅切回原歌单并提示
        let pos = self.cached_tracks.iter().position(|r| r.track.id == track_id);
        if let Some(i) = pos {
            self.selected_row = Some(i);
            self.scroll_to_current = true;
        } else {
            self.scroll_to_current = false;
            self.toast(tr(Key::ToastNotInView));
        }
        self.show_settings = false;
    }

    fn session_origin_playlist(&self) -> Option<i64> {
        // session.queue 的起始曲目所在列表信息保存在 origin_playlist 字段（None 则退回当前选中的歌单）
        self.origin_playlist
    }

    /// 立即持久化会话与分栏宽度。
    fn persist_session(&mut self) {
        let mut s = self
            .session
            .as_ref()
            .map(|s| s.to_session(self.position_ms, self.volume, self.muted, self.state == PlaybackState::Playing))
            .unwrap_or_default();
        s.playlist_id = self.origin_playlist.or(self.playlist_id);
        s.browse_playlist_id = self.playlist_id;
        s.shuffle = self.shuffle;
        s.repeat = self.repeat;
        self.library.save_session(&s);
        self.library.save_ui(&self.ui_settings);
        self.session_dirty = false;
        self.session_dirty_since = None;
    }


/// 格式化秒数时间戳为 `MM-DD HH:mm`（本地时区偏移简化按 UTC+8/本地估算：用系统当前时区偏移不可知时回退日期）。
    fn format_time(ms: u64) -> String {
        let s = ms / 1000;
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

// ---------------------------------------------------------------- App 实现

impl<A: AudioPort + 'static, L: LibraryPort + 'static, C: CoverPort + 'static> MusicApp<A, L, C> {
    /// 每帧入口：恢复会话、轮询后台端口、刷新缓存。`App::update` 与 `App::ui` 都会调用。
    pub fn tick(&mut self) {
        if !self.restored {
            self.restore_session();
            // 性能压测调试开关：CPUI_MUSIC_AUTOPLAY=1 时启动即开始播放当前会话曲目或媒体库第一首
            if std::env::var_os("CPUI_MUSIC_AUTOPLAY").is_some() {
                if self.session.is_some() {
                    self.toggle_play_pause();
                } else if let Some(first) = self.library.playlists().first().map(|r| r.playlist.id) {
                    self.play_playlist(first, 0);
                }
            }
        }
        self.poll_background();
        self.refresh_cache();
        if self.session_dirty && self.session_dirty_since.map(|t| t.elapsed() >= Duration::from_millis(500)).unwrap_or(false) {
            self.persist_session();
        }
    }
}

impl<A: AudioPort + 'static, L: LibraryPort + 'static, C: CoverPort + 'static> App for MusicApp<A, L, C> {
    fn update(&mut self, app: &mut cpui::AppControl<'_>) {
        self.tick();
        if self.close_settings_flag_only {
            self.close_settings_flag_only = false;
            app.close_window(Window::named(WINDOW_SETTINGS_NAME));
        }
        if !app.windows().contains(&Window::MAIN) {
            app.quit();
        }
    }

    fn close_requested(&mut self, window: cpui::Window) -> bool {
        if window == Window::named(WINDOW_SETTINGS_NAME) {
            self.settings_win_open = false;
            self.show_settings = false;
            return true;
        }
        self.persist_session();
        true
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        let frame_t0 = if frame_log_enabled() { Some(std::time::Instant::now()) } else { None };
        self.tick();
        // 原生菜单必须在 winit 完成 mainMenu 初始化后（首帧）挂载
        if !self.native_menu_installed {
            if let Some(tx) = self.native_menu_tx.clone() {
                self.native_menu_installed = crate::macos_menu::install_native_menu(tx);
            }
        }
        self.handle_native_menu_events(ui);
        if !self.theme_applied {
            ui.set_keymap(default_keymap());
            let lang = self.ui_settings.language;
            i18n::set_language(lang);
            ui.set_locale(lang.locale());
            self.applied_language = lang;
            self.theme_applied = true;
        }
        if !self.wakers_installed {
            let w = ui.waker();
            self.audio.set_waker(w.clone());
            self.library.set_waker(w.clone());
            self.covers.set_waker(w.clone());
            crate::macos_menu::update_waker(w);
            self.wakers_installed = true;
        }
        self.sync_theme(ui);
        // 操作反馈统一在窗口顶部居中弹出（默认右下角离视线太远，且易误认成系统通知）
        ui.set_toast_position(ToastPosition::TopCenter);
        // 独立设置窗口分支：在该窗口里画左侧导航+右侧卡片，主窗口始终正常画播放器
        if ui.window() == Window::named(WINDOW_SETTINGS_NAME) {
            self.show_settings = true;
            self.settings_win_open = true;
            if ui.key_pressed(cpui::Key::Escape) {
                self.settings_win_open = false;
                self.show_settings = false;
                ui.close_window();
                return;
            }
            self.sync_language_ui(ui);
            self.settings_window_content(ui);
            // 设置窗口里触发的确认弹窗（如移除文件夹）直接在本窗口内弹出，所见即所得
            self.dialogs_ui(ui);
            return;
        }
        // 主窗口：打开设置小窗期间处理 Escape 关闭；点原生红绿灯关闭由 close_requested 清标志
        if self.settings_win_open && ui.key_pressed(cpui::Key::Escape) {
            self.settings_win_open = false;
            self.show_settings = false;
            self.close_settings_flag_only = true;
        }
        self.sync_language_ui(ui);
        self.apply_keyboard(ui);
        for t in std::mem::take(&mut self.pending_toasts) {
            let short_ok = t == tr(Key::SavedFile) || t == tr(Key::AddedToPlayNext);
            let toast = ui.toast(&t);
            if short_ok {
                toast.duration(Duration::from_secs(3));
            }
        }
        self.handle_file_dialogs(ui);
        self.handle_dropped_files(ui);

        ui.column().fill().min_w(0).children(|ui| {
            ui.column().fill().min_w(0).children(|ui| {
                self.three_columns(ui);
            });
            self.transport_bar(ui);
        });
        self.search_panel_overlay(ui);
        self.dialogs_ui(ui);
        if self.state == PlaybackState::Playing {
            ui.request_repaint_after(Duration::from_secs(1));
        }
        if let Some(t0) = frame_t0 {
            record_frame_ms(t0.elapsed().as_secs_f64() * 1000.0);
            if frame_log_state_changed(self.state, self.position_ms) {
                eprintln!("[state] {:?} pos={}ms dur={}ms track={:?}", self.state, self.position_ms, self.duration_ms, self.current);
            }
        }
    }
}

const DIALOG_PLAYLIST_NAME: &str = "playlist-name";
const DIALOG_SMART: &str = "edit-smart";
const DIALOG_DELETE_PLAYLIST: &str = "delete-playlist";
const DIALOG_REMOVE_FOLDER: &str = "remove-folder";
const DIALOG_EDIT_TRACK: &str = "edit-track";
const DIALOG_TRASH_FILE: &str = "trash-file";
const FILE_DIALOG_FOLDER: &str = "add-folder";
const WINDOW_SETTINGS_NAME: &str = "settings";
/// 滚动条可拖动区域宽度：列表右侧留出这段宽度，按住拖动滚动条时不触发窗口拖动。
const SCROLLBAR_STRIP: f32 = 14.0;

/// 独立设置小窗口的创建参数：主窗口的子窗口，悬浮在主窗口之上、随主窗口移动；内容延伸到标题栏，与主窗口一样只留原生红绿灯融入背景。
fn settings_window_options() -> Options {
    Options::new(tr(Key::Settings))
        .size(720, 500)
        .min_size(640, 420)
        .centered()
        .resizable(true)
        .integrated_title_bar(true)
        .parent(Window::MAIN)
}

struct PlaylistDrag {
    id: i64,
}

struct TrackDrag {
    from: usize,
    track_id: i64,
}

/// 设置左侧导航项：整行 30px 高、激活时整行底色，和主窗口播放列表行一致。
struct SettingsNavItem<'a> {
    label: &'a str,
    icon: IconName,
    selected: bool,
}

impl cpui::Widget for SettingsNavItem<'_> {
    fn show(self, ui: &mut Ui<'_>) -> cpui::Response {
        let t = ui.theme();
        let bg = if self.selected { t.muted } else { t.background };
        let fg = if self.selected { t.foreground } else { t.foreground.mix(t.background, 0.15) };
        let icon_color = if self.selected { t.foreground } else { t.foreground.mix(t.background, 0.15) };
        let (_, r) = ui
            .container(Style::row().w_fill().h(30).items_center().px(10).gap(6).bg(bg))
            .hover(|s| s.bg(t.background.mix(t.accent, 0.06)))
            .children_with_response(|ui| {
                ui.icon(self.icon).text_color(icon_color);
                ui.text(self.label).text_color(fg).truncate().w(Sizing::Grow(1.0));
            });
        r
    }
}

/// 只画图标的无底按钮（用于曲目列表状态列），悬停时给一块淡底提示可点击；无障碍读作按钮并带名称。
struct IconActionButton {
    icon: IconName,
    color: cpui::Color,
}

impl cpui::Widget for IconActionButton {
    fn show(self, ui: &mut Ui<'_>) -> cpui::Response {
        let t = ui.theme();
        let (_, r) = ui
            .container(Style::row().w(24).h(24).items_center().justify_center().rounded(t.radius_sm))
            .hover(|s| s.bg(t.muted))
            .children_with_response(|ui| {
                ui.icon(self.icon).text_color(self.color);
            });
        r
    }
}

/// 设置界面左侧导航页。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Appearance,
    Files,
    About,
}

impl SettingsTab {
    const ALL: [SettingsTab; 4] = [SettingsTab::General, SettingsTab::Appearance, SettingsTab::Files, SettingsTab::About];

    fn label(self) -> &'static str {
        match self {
            SettingsTab::General => tr(Key::SettingsTabGeneral),
            SettingsTab::Appearance => tr(Key::SettingsTabAppearance),
            SettingsTab::Files => tr(Key::SettingsTabFiles),
            SettingsTab::About => tr(Key::SettingsTabAbout),
        }
    }

    fn icon(self) -> IconName {
        match self {
            SettingsTab::General => IconName::Settings,
            SettingsTab::Appearance => IconName::Palette,
            SettingsTab::Files => IconName::Folder,
            SettingsTab::About => IconName::Info,
        }
    }

}

enum MenuAction {
    Play(usize),
    PlayNext(usize),
    Edit(usize),
    Remove(usize),
    Trash(usize),
    RevealInFinder(usize),
}

enum SidebarMenuAction {
    Play,
    Rename,
    EditRule,
    Delete,
}

impl<A: AudioPort, L: LibraryPort, C: CoverPort> MusicApp<A, L, C> {
    fn apply_keyboard(&mut self, ui: &mut Ui<'_>) {
        if ui.action(Action::PlayPause) {
            self.toggle_play_pause();
        }
        if ui.action(Action::Next) {
            self.next_track();
        }
        if ui.action(Action::Prev) {
            self.prev_track();
        }
        if ui.action(Action::TogglePlayMode) {
            self.cycle_play_mode();
        }
        if ui.action(Action::Rescan) {
            let r = self.library.rescan();
            if self.report(r).is_some() {
                self.cached_dirty = true;
                self.toast(tr(Key::ToastRescanning));
            }
        }
        // 主窗口里 ⌘,（Action::OpenSettings）打开或聚焦独立设置小窗口
        if ui.action(Action::OpenSettings) || ui.shortcut_pressed(cpui::Shortcut::command(',')) {
            self.request_settings_open(ui);
        }
        if ui.action(Action::NewPlaylist) {
            self.open_new_playlist(PlaylistKind::Normal);
        }
        if ui.action(Action::NewSmartPlaylist) {
            self.open_new_playlist(PlaylistKind::Smart);
        }
        // shortcut_pressed 比 action 可靠：macOS 下系统菜单 ⌘F 会先截走按键，这里同时兜住直接按键路径
        if ui.action(Action::FocusSearch) || ui.shortcut_pressed(cpui::Shortcut::command('f')) {
            self.request_search_focus();
        }
    }

    fn handle_file_dialogs(&mut self, ui: &mut Ui<'_>) {
        let chosen = ui.file_dialog_result(FILE_DIALOG_FOLDER).map(|p| p.to_vec());
        if let Some(paths) = chosen {
            if let Some(p) = paths.first() {
                self.add_folder(p);
            }
        }
    }

    fn handle_dropped_files(&mut self, ui: &mut Ui<'_>) {
        // 拖入悬停期间计算目标普通列表：优先指针所在左栏行，否则当前选中的普通列表
        let mut hovered_pid: Option<i64> = None;
        if ui.files_hovering() {
            if let Some((px, py)) = ui.pointer() {
                for (pid, rect) in &self.sidebar_row_rects {
                    if rect.contains(px, py) && self.playlist_row(*pid).is_some_and(|r| r.playlist.kind == PlaylistKind::Normal) {
                        hovered_pid = Some(*pid);
                        break;
                    }
                }
            }
        }
        self.file_drop_target = hovered_pid.or_else(|| {
            if self.is_searching() {
                return None;
            }
            self.playlist_id.filter(|pid| self.playlist_row(*pid).is_some_and(|r| r.playlist.kind == PlaylistKind::Normal))
        });

        if ui.dropped_files().is_empty() {
            return;
        }
        let paths: Vec<PathBuf> = ui.dropped_files().to_vec();
        let Some(pid) = self.file_drop_target else {
            self.toast(tr(Key::ToastSmartNoAdd));
            return;
        };
        self.add_paths_to_playlist(pid, &paths);
    }

    /// 把 Finder 拖入的路径解析入库并追加到普通列表末尾。
    fn add_paths_to_playlist(&mut self, pid: i64, paths: &[PathBuf]) {
        let res = self.library.ensure_tracks(paths);
        match self.report(res) {
            Some(ids) if !ids.is_empty() => {
                let n = ids.len();
                let r = self.library.add_tracks(pid, &ids);
                if self.report(r).is_some() {
                    self.cached_dirty = true;
                    let name = self.playlist_name(pid).unwrap_or_default();
                    self.toast(tr_n(Key::ToastAddedOne, Key::ToastAddedMany, n, &[("n", &n.to_string()), ("name", &name)]));
                }
            }
            Some(_) => {}
            None => {}
        }
    }

    fn playlist_name(&self, pid: i64) -> Option<String> {
        self.playlist_row(pid).map(|p| p.playlist.name.clone())
    }

    /// 把曲目行拖到左栏另一个普通播放列表：追加到目标列表末尾并提示。
    fn handle_track_drop_to_playlist(&mut self, track_id: i64, target_pid: i64) {
        let Some(target) = self.playlist_row(target_pid) else { return };
        if target.playlist.kind != PlaylistKind::Normal {
            return;
        }
        if Some(target_pid) == self.playlist_id {
            return; // 本列表内的移动由行内 drop 处理
        }
        let name = target.playlist.name.clone();
        let r = self.library.add_tracks(target_pid, &[track_id]);
        if self.report(r).is_some() {
            self.cached_dirty = true;
            self.toast(tr_fmt(Key::ToastAddedOne, &[("name", &name)]));
        }
    }

    // ------------------------------------------------------------ 三栏

    fn three_columns(&mut self, ui: &mut Ui<'_>) {
        self.sidebar_row_rects.clear();
        self.track_drag_over = None;
        if self.folders_cache.is_empty() {
            self.empty_welcome(ui);
            return;
        }
        // 左右外栏固定宽度，不可拖拽调整；中间列表吃掉剩余宽度
        let left_w = 220.0_f32;
        let right_w = 340.0_f32;
        self.ui_settings.left_w = left_w;
        self.ui_settings.right_w = right_w;
        ui.row().fill().min_w(0).children(|ui| {
            ui.column().w(left_w).min_w(0).h_fill().children(|ui| {
                self.sidebar(ui);
            });
            ui.container(Style::column().w(1).h_fill().bg(t_border_subtle(ui))).children(|_| {});
            ui.column().w(Sizing::Grow(1.0)).min_w(0).h_fill().children(|ui| {
                self.track_list(ui);
            });
            ui.container(Style::column().w(1).h_fill().bg(t_border_subtle(ui))).children(|_| {});
            ui.column().w(right_w).min_w(0).h_fill().children(|ui| {
                self.now_playing(ui);
            });
        });
    }

    fn empty_welcome(&mut self, ui: &mut Ui<'_>) {
        let mut add = false;
        ui.empty(tr(Key::WelcomeTitle))
            .icon(IconName::FolderPlus)
            .description(tr(Key::WelcomeDesc))
            .children(|ui| {
                if ui.button(tr(Key::AddMusicFolder)).primary().clicked() {
                    add = true;
                }
            });
        if let Some((done, total)) = self.library.scanning_progress().or(self.scan_progress) {
            ui.column().w_fill().items_center().children(|ui| {
                let frac = if total > 0 { Some(done as f64 / total as f64) } else { None };
                ui.progress(frac).w(240);
                ui.text(tr_fmt(Key::ScanningProgress, &[("done", &done.to_string()), ("total", &total.to_string())])).muted().text_sm();
            });
        }
        if add {
            ui.show_file_dialog(FILE_DIALOG_FOLDER, FileDialog::open_folder().title(tr(Key::ChooseMusicFolder).to_string()));
        }
    }

    // ------------------------------------------------------------ 左栏

    fn sidebar(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        ui.column().fill().bg(t.background).children(|ui| {
            let insets = ui.title_bar_insets();
            // 左栏顶部行兼作拖窗区：固定 44 高（内部上下留白避开红绿灯由 title_bar_insets 控制），底线与中栏表头对齐成一条线
            let pl_pad = if insets.left > 40.0 { insets.left + 6.0 } else { 14.0 };
            ui.row().w_fill().h(44).items_center().justify_between().pl(pl_pad).pr(10).pt(6).drag_window().children(|ui| {
                ui.text(tr(Key::Playlists)).text_sm().muted();
                ui.row().items_center().gap(2).children(|ui| {
                    let active_search = self.is_searching() || self.search_panel_open;
                    let search_btn = ui
                        .button(tr(Key::SearchAria))
                        .icon(IconName::Search)
                        .ghost()
                        .small()
                        .icon_only()
                        .aria_label(tr(Key::SearchAria))
                        .tooltip(tr(Key::SearchAria));
                    let search_btn = if active_search { search_btn.outline() } else { search_btn };
                    if search_btn.clicked() {
                        if self.search_panel_open {
                            self.collapse_search_input(ui);
                        } else {
                            self.request_search_focus();
                        }
                    }
                    if ui.button(tr(Key::NewPlaylist)).icon(IconName::Plus).ghost().small().icon_only().tooltip(tr(Key::NewPlaylist)).clicked() {
                        self.open_new_playlist(PlaylistKind::Normal);
                    }
                });
            });
            ui.container(Style::column().w_fill().h(1).bg(t.border)).children(|_| {});

            let current = if self.is_searching() { None } else { self.playlist_id };
            let mut cross_track_drop: Option<(i64, i64)> = None;
            let mut cross_track_hover: Option<i64> = None;
            let mut rects: Vec<(i64, cpui::Rect)> = Vec::new();
            let mut clicked_id: Option<i64> = None;
            let mut dbl_id: Option<i64> = None;
            let mut menu_action: Option<(i64, SidebarMenuAction)> = None;
            let mut drop_move: Option<(i64, i64)> = None;
            let sidebar_list = ui.list(self.playlists.len())
                .row_height(40)
                .fill()
                .row_key(|i| self.playlists[i].playlist.id)
                .show(|ui, i| {
                    let row = &self.playlists[i];
                    let p = &row.playlist;
                    let selected = current == Some(p.id);
                    let is_drop_target = self.file_drop_target == Some(p.id) && ui.files_hovering();
                    let is_track_over = self.track_drag_over == Some(p.id) && p.kind == PlaylistKind::Normal;
                    let bg = if is_drop_target || is_track_over {
                        t.muted
                    } else if selected {
                        t.muted
                    } else {
                        t.background
                    };
                    let fg = if selected { t.foreground } else { t.foreground.mix(t.background, 0.15) };
                    let mut row_el = ui
                        .row()
                        .w_fill()
                        .h(40)
                        .items_center()
                        .px(10)
                        .gap(6)
                        .bg(bg);
                    if is_drop_target || is_track_over {
                        row_el = row_el.border(1, t.accent);
                    }
                    let (_, r) = row_el.hover(|s| s.bg(t.background.mix(t.accent, 0.06))).children_with_response(|ui| {
                        ui.icon(match p.kind {
                            PlaylistKind::Smart => IconName::Sparkle,
                            PlaylistKind::Library => IconName::Music,
                            PlaylistKind::Normal => IconName::MusicNote,
                        });
                        ui.text(&p.name).text_color(fg).truncate().w(Sizing::Grow(1.0));
                        ui.text(format_args!("{}", row.count)).text_sm().muted();
                    });
                    rects.push((p.id, r.rect()));
                    let mut dt_track = ui.drop_target::<TrackDrag>(&r);
                    if dt_track.hovered() && p.kind == PlaylistKind::Normal {
                        cross_track_hover = Some(p.id);
                    }
                    if let Some(d) = dt_track.drop() {
                        cross_track_drop = Some((d.track_id, p.id));
                    }
                    if r.clicked() {
                        clicked_id = Some(p.id);
                    }
                    if r.double_clicked() {
                        dbl_id = Some(p.id);
                    }
                    ui.context_menu(&r).children(|ui| {
                        if ui.menu_item(tr(Key::Play)).clicked() {
                            menu_action = Some((p.id, SidebarMenuAction::Play));
                        }
                        if p.kind != PlaylistKind::Library {
                            if ui.menu_item(tr(Key::Rename)).clicked() {
                                menu_action = Some((p.id, SidebarMenuAction::Rename));
                            }
                            if p.kind == PlaylistKind::Smart && ui.menu_item(tr(Key::EditRule)).clicked() {
                                menu_action = Some((p.id, SidebarMenuAction::EditRule));
                            }
                            ui.menu_separator();
                            if ui.menu_item(tr(Key::Delete)).danger().clicked() {
                                menu_action = Some((p.id, SidebarMenuAction::Delete));
                            }
                        }
                    });
                    if p.kind != PlaylistKind::Library {
                        let _ = ui.drag_source(&r, || PlaylistDrag { id: p.id });
                        let mut dt = ui.drop_target::<PlaylistDrag>(&r);
                        if let Some(d) = dt.drop() {
                            drop_move = Some((d.id, p.id));
                        }
                    }
                });
            // 列表行之外、滚动条之外的空白处：按下拖动窗口，双击最大化/还原；行内和滚动条保持原交互
            let list_rect = sidebar_list.rect();
            if ui.input().pressed
                && ui.pointer().is_some_and(|(px, py)| {
                    list_rect.contains(px, py) && px < list_rect.right() - SCROLLBAR_STRIP && !rects.iter().any(|(_, r)| r.contains(px, py))
                })
            {
                ui.drag_window();
            }
            if sidebar_list.double_clicked() {
                ui.set_window_maximized(!ui.window_maximized());
            }
            self.sidebar_row_rects = rects;
            if cross_track_hover.is_some() {
                self.track_drag_over = cross_track_hover;
            }
            if let Some((tid, target_pid)) = cross_track_drop {
                self.handle_track_drop_to_playlist(tid, target_pid);
            }
            if let Some((from, to)) = drop_move {
                let mut ids: Vec<i64> = self.playlists.iter().filter(|p| p.playlist.kind != PlaylistKind::Library).map(|p| p.playlist.id).collect();
                if from != to {
                    if let (Some(a), Some(b)) = (ids.iter().position(|x| *x == from), ids.iter().position(|x| *x == to)) {
                        let item = ids.remove(a);
                        ids.insert(b, item);
                        let r = self.library.reorder_playlists(&ids);
                        if self.report(r).is_some() {
                            self.cached_dirty = true;
                        }
                    }
                }
            }
            if let Some((pid, act)) = menu_action {
                match act {
                    SidebarMenuAction::Play => {
                        self.search_input.clear();
                        self.search_query.clear();
                        self.search_panel_open = false;
                        self.play_playlist(pid, 0);
                    }
                    SidebarMenuAction::Rename => {
                        let kind = self.playlists.iter().find(|p| p.playlist.id == pid).map(|p| p.playlist.kind).unwrap_or(PlaylistKind::Normal);
                        let name = self.playlist_name(pid).unwrap_or_default();
                        self.open_rename(pid, kind, &name);
                    }
                    SidebarMenuAction::EditRule => self.open_new_smart(Some(pid)),
                    SidebarMenuAction::Delete => {
                        let name = self.playlist_name(pid).unwrap_or_default();
                        self.dialogs.push(Dialog::ConfirmDeletePlaylist { id: pid, name });
                    }
                }
            }
            if let Some(pid) = dbl_id {
                self.search_input.clear();
                self.search_query.clear();
                self.search_panel_open = false;
                self.play_playlist(pid, 0);
                self.cached_dirty = true;
            } else if let Some(pid) = clicked_id {
                // 点左栏歌单优先级高于搜索：即便点的就是原歌单，也要退出搜索回到它
                self.search_input.clear();
                self.search_query.clear();
                self.search_panel_open = false;
                self.playlist_id = Some(pid);
                self.selected_row = None;
                self.cached_dirty = true;
            }

            if let Some((done, total)) = self.scan_progress {
                ui.separator();
                ui.row().w_fill().items_center().px(10).py(6).gap(8).children(|ui| {
                    ui.text(tr_fmt(Key::ScanningShort, &[("done", &done.to_string()), ("total", &total.to_string())])).text_sm().muted().w_fill();
                });
            }

            // 搜索状态条放左栏底部（不插在歌单列表上方推动行位置）：收起输入框后保留显示，点它重新改词，点 × 清空退出搜索
            if self.is_searching() && !self.search_panel_open {
                let label = tr_fmt(Key::SearchTagLabel, &[("q", &self.search_query)]);
                let mut reopen = false;
                let mut clear_tag = false;
                ui.row().w_fill().h(34).items_center().px(8).gap(2).bg(t.accent.alpha(0.08)).children(|ui| {
                    if ui.button(label.clone()).icon(IconName::Search).ghost().small().w_fill().tooltip(label).clicked() {
                        reopen = true;
                    }
                    if ui
                        .button(tr(Key::ClearSearch))
                        .icon(IconName::Close)
                        .ghost()
                        .small()
                        .icon_only()
                        .aria_label(tr(Key::ClearSearch))
                        .tooltip(tr(Key::ClearSearch))
                        .clicked()
                    {
                        clear_tag = true;
                    }
                });
                if reopen {
                    self.request_search_focus();
                } else if clear_tag {
                    self.clear_search(ui);
                }
            }
        });
    }

    fn open_new_playlist(&mut self, kind: PlaylistKind) {
        let name = self.suggest_playlist_name();
        self.new_playlist_smart_draft = draft_from_rule(None, &name, &Rule::default());
        self.dialogs.push(Dialog::PlaylistName { id: None, kind, name });
    }

    fn suggest_playlist_name(&self) -> String {
        let existing: Vec<&str> = self.playlists.iter().filter(|p| p.playlist.kind == PlaylistKind::Normal).map(|p| p.playlist.name.as_str()).collect();
        let mut n = existing.len() + 1;
        loop {
            let name = tr_fmt(Key::DefaultNewPlaylist, &[("n", &n.to_string())]);
            if !existing.contains(&name.as_str()) {
                return name;
            }
            n += 1;
        }
    }

    fn open_rename(&mut self, id: i64, kind: PlaylistKind, name: &str) {
        self.dialogs.push(Dialog::PlaylistName { id: Some(id), kind, name: name.to_string() });
    }

    fn open_new_smart(&mut self, id: Option<i64>) {
        match id {
            None => {
                let name = tr_fmt(Key::DefaultNewSmartPlaylist, &[("n", &(self.playlists.iter().filter(|p| p.playlist.kind == PlaylistKind::Smart).count() + 1).to_string())]);
                let rule = Rule::default();
                self.dialogs.push(Dialog::SmartEditor(draft_from_rule(None, &name, &rule)));
            }
            Some(pid) => {
                let name = self.playlist_name(pid).unwrap_or_default();
                let rule = self.library.load_rule(pid).unwrap_or_default();
                self.dialogs.push(Dialog::SmartEditor(draft_from_rule(Some(pid), &name, &rule)));
            }
        }
    }

    // ------------------------------------------------------------ 中栏

    /// 列宽拖拽算法：被拖列左缘固定、右缘跟手，差额优先由右邻列吸收/补足，右侧不够再向左邻分摊。
    /// `base` 与目标都是像素宽度，写回 `ui_settings.columns` 时按总和 1000 归一化为比例权重（供 Grow(w) 使用）。
    fn resize_columns_with_widths(&mut self, id: ColumnId, target_w: f32, base: &[ColumnSpec]) -> Vec<ColumnSpec> {
        let mut out: Vec<ColumnSpec> = base.to_vec();
        let Some(pos) = out.iter().position(|c| c.id == id) else { return out };
        let n = out.len();
        let total: f32 = base.iter().map(|c| c.width).sum();
        if n == 0 {
            return out;
        }
        if n < 2 {
            out[0].width = target_w.clamp(id.min_width(), 1200.0);
            self.write_column_weights(&out);
            return out;
        }
        let other_min_sum: f32 = out.iter().enumerate().filter(|(k, _)| *k != pos).map(|(_, c)| c.id.min_width()).sum();
        let max_me = (total - other_min_sum).max(id.min_width()).min(1200.0);
        out[pos].width = target_w.clamp(id.min_width(), max_me);

        let rest_now: f32 = out.iter().enumerate().filter(|(k, _)| *k != pos).map(|(_, c)| c.width).sum();
        let rest_target = (total - out[pos].width).max(0.0);

        if rest_target >= rest_now {
            // 被拖列变窄：多出的空间优先给右邻第一列，没有右邻则按占比分给左邻列
            let extra = rest_target - rest_now;
            if pos + 1 < n {
                out[pos + 1].width += extra;
            } else {
                let left_sum: f32 = out[..pos].iter().map(|c| c.width).sum();
                for k in 0..pos {
                    out[k].width += if left_sum > 0.0 { extra * out[k].width / left_sum } else { extra / pos as f32 };
                }
            }
        } else {
            // 被拖列变宽：差额从右邻依次让出（右邻优先到最小宽），不够再向左邻要
            let need = rest_now - rest_target;
            let mut remaining = need;
            for k in ((pos + 1)..n).chain((0..pos).rev()) {
                if remaining <= 0.001 {
                    break;
                }
                let room = (out[k].width - out[k].id.min_width()).max(0.0);
                let take = room.min(remaining);
                out[k].width -= take;
                remaining -= take;
            }
        }

        self.write_column_weights(&out);
        out
    }

    /// 把像素宽度列表按总和 1000 归一化成比例权重存到 `ui_settings.columns`，确保窗口缩放时按比例伸缩。
    fn write_column_weights(&mut self, rendered: &[ColumnSpec]) {
        let sum: f32 = rendered.iter().map(|c| c.width).sum();
        let scale = if sum > 1.0 { 1000.0 / sum } else { 1.0 };
        let mut written_sum = 0.0_f32;
        for spec in rendered {
            if let Some(cfg) = self.ui_settings.columns.iter_mut().find(|c| c.id == spec.id) {
                cfg.width = (spec.width * scale).round().max(1.0);
                written_sum += cfg.width;
            }
        }
        // 修正四舍五入产生的 1~3 个权重零头，补给标题列保持总和严格为 1000
        if let Some(title) = self.ui_settings.columns.iter_mut().find(|c| c.id == ColumnId::Title) {
            title.width = (title.width + (1000.0 - written_sum)).max(1.0);
        }
    }

    fn track_list(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        // 把用户设置的相对权重换算为当前面板下的像素宽，仅用于对齐绘制（单元格本身用 Grow 权重由布局器按比例分配）
        let visible_cols: Vec<ColumnSpec> = self.ui_settings.columns.iter().filter(|c| c.visible).cloned().collect();
        let artist_col_visible = visible_cols.iter().any(|c| c.id == ColumnId::Artist);

        ui.column().fill().min_w(0).bg(t.background).children(|ui| {
            let is_search = self.is_searching();
            if !is_search && self.playlists.iter().all(|p| self.playlist_id != Some(p.playlist.id)) {
                ui.empty(tr(Key::NoPlaylists)).description(tr(Key::NoPlaylistsHint));
                return;
            }
            let pid = self.playlist_id.unwrap_or(library::BUILTIN_LIBRARY_PLAYLIST_ID);
            let is_normal = !is_search && self.playlists.iter().any(|p| self.playlist_id == Some(p.playlist.id) && p.playlist.kind == PlaylistKind::Normal);

            // 表头底色与列表背景完全一致，去掉四周粗边框和灰色底块，只留一条极细底线与中栏无缝融合
            ui.row().w_fill().h(44).items_center().px(8).bg(t.background).children(|ui| {
                let weights: Vec<ColumnSpec> = self.ui_settings.columns.iter().filter(|c| c.visible).cloned().collect();
                self.header_row(ui, &weights);
            });
            ui.container(Style::column().w_fill().h(1).bg(t.border)).children(|_| {});

            // 应用表头列顺序拖拽的结果：状态、封面固定在前两列不动，其它列按插入前/后排序
            if let Some((from_id, to_id)) = self.header_col_drop.take() {
                let mut order: Vec<ColumnId> = self.ui_settings.columns.iter().map(|c| c.id).collect();
                if let (Some(a), Some(b)) = (order.iter().position(|x| *x == from_id), order.iter().position(|x| *x == to_id)) {
                    if a != b && a >= 2 && b >= 2 {
                        let item = order.remove(a);
                        // 插入语义：拖到目标列右半则放其后、左半放其前（由 col_drop 给出 after 布尔，简化为放置到目标位置）
                        order.insert(b, item);
                        let mut by_id = std::collections::HashMap::new();
                        for c in std::mem::take(&mut self.ui_settings.columns) {
                            by_id.insert(c.id, c);
                        }
                        self.ui_settings.columns = order.into_iter().filter_map(|id| by_id.remove(&id)).collect();
                        self.mark_session_dirty();
                    }
                }
            }

            if !is_search && self.file_drop_target == Some(pid) && ui.files_hovering() {
                if let Some(prow) = self.playlists.iter().find(|p| p.playlist.id == pid) {
                    let name = prow.playlist.name.clone();
                    let _ = ui
                        .container(Style::row().w_fill().px(10).py(6).bg(t.accent.alpha(0.12)).rounded(t.radius).border(1, t.accent).items_center())
                        .children_with_response(move |ui| {
                            ui.text(tr_fmt(Key::DropToAdd, &[("name", &name)])).text_sm().text_color(t.accent);
                        });
                }
            }

            if self.cached_tracks.is_empty() {
                if is_search {
                    let q = self.search_query.clone();
                    ui.empty(tr_fmt(Key::NoSearchMatches, &[("q", &q)])).description(tr(Key::NoSearchMatchesHint));
                } else if let Some(prow) = self.playlists.iter().find(|p| p.playlist.id == pid).cloned() {
                    if prow.playlist.kind == PlaylistKind::Smart {
                        let mut edit = false;
                        ui.empty(tr(Key::NoSmartMatches)).children(|ui| {
                            if ui.button(tr(Key::EditRule)).outline().clicked() {
                                edit = true;
                            }
                        });
                        if edit {
                            self.open_new_smart(Some(prow.playlist.id));
                        }
                    } else if prow.playlist.kind == PlaylistKind::Library {
                        if self.scan_progress.is_some() {
                            ui.empty(tr(Key::ScanningFolders)).description(tr(Key::ScanningFoldersDesc));
                        } else {
                            ui.empty(tr(Key::EmptyLibrary)).description(tr(Key::EmptyLibraryDesc));
                        }
                    } else {
                        ui.empty(tr(Key::EmptyPlaylist)).description(tr(Key::EmptyPlaylistDesc));
                    }
                }
                return;
            }

            let rows = &self.cached_tracks;
            let thumb_map = &self.thumb_cache;
            let count = rows.len();
            let current = self.current;
            let state = self.state;
            let selected = self.selected_row;
            let mut clicked: Option<usize> = None;
            let mut double: Option<usize> = None;
            let mut row_status_clicked: Option<(usize, i64)> = None;
            let mut menu_action: Option<MenuAction> = None;
            let mut drop_move: Option<(usize, usize)> = None;
            let mut thumb_reqs: Vec<(i64, String, PathBuf)> = Vec::new();
            let mut visible_thumbs: std::collections::HashSet<i64> = std::collections::HashSet::new();
            let list = ui
                .list(count)
                .row_height(54)
                .fill()
                .row_key(|i| rows[i].track.id)
                .show(|ui, i| {
                    let row = &rows[i];
                    let tsum = &row.track;
                    let is_current = current == Some(tsum.id);
                    let is_selected = selected == Some(i);
                    let missing = tsum.missing;
                    visible_thumbs.insert(tsum.id);
                    let bg = if is_current {
                        t.background.mix(t.accent, 0.10)
                    } else if is_selected {
                        t.background.mix(t.accent, 0.14)
                    } else {
                        t.background
                    };
                    let fg = if missing { t.muted_foreground } else { t.foreground };
                    let title_color = if is_current { t.accent } else { fg };
                    let muted_fg = t.muted_foreground;
                    let show_2line_title = !artist_col_visible;

                    let (_, r) = ui
                        .row()
                        .w_fill()
                        .h(54)
                        .items_center()
                        .px(8)
                        .bg(bg)
                        .hover(|s| s.bg(t.muted))
                        .children_with_response(|ui| {
                            for spec in visible_cols.iter() {
                                let w = spec.width.max(1.0);
                                ui.row().w(Sizing::Grow(w)).min_w(0).h_fill().items_center().px(4).children(|ui| {
                                    match spec.id {
                                        ColumnId::Cover => {
                                            if !missing {
                                                if let Some(bmp) = thumb_map.get(&tsum.id) {
                                                    ui.image(bmp).alt(tr(Key::CoverThumbAlt)).w(40).h(40);
                                                } else {
                                                    thumb_reqs.push((tsum.id, format!("{}-{}-e{}", tsum.id, tsum.updated_at, self.ui_settings.embedded_cover_first as u8), PathBuf::from(&tsum.path)));
                                                    ui.container(Style::column().w(40).h(40).rounded(t.radius_sm).bg(t.muted).items_center().justify_center()).children(|ui| {
                                                        ui.icon(IconName::MusicNote).text_color(muted_fg);
                                                    });
                                                }
                                            } else {
                                                ui.container(Style::column().w(40).h(40).rounded(t.radius_sm).bg(t.muted).items_center().justify_center()).children(|ui| {
                                                    ui.icon(IconName::MusicNote).text_color(muted_fg);
                                                });
                                            }
                                        }
                                        ColumnId::Status => {
                                            if is_current {
                                                // 状态图标是可点击按钮：正在播放显示暂停图标，已暂停/停止显示播放图标
                                                let ic = if state == PlaybackState::Playing { IconName::Pause } else { IconName::Play };
                                                let icon_label = if state == PlaybackState::Playing { tr(Key::StatusPlaying) } else { tr(Key::StatusPaused) };
                                                let status = ui
                                                    .add(IconActionButton { icon: ic, color: t.accent })
                                                    .aria_role(cpui::accesskit::Role::Button)
                                                    .aria_label(icon_label)
                                                    .response();
                                                if status.clicked() {
                                                    row_status_clicked = Some((i, tsum.id));
                                                }
                                            } else if missing {
                                                ui.icon(IconName::Alert).text_color(muted_fg);
                                            }
                                        }
                                        ColumnId::Title if show_2line_title => {
                                            ui.column().w_fill().justify_center().gap(2).children(|ui| {
                                                ui.text(cell_text(ColumnId::Title, tsum))
                                                    .text_color(title_color).truncate().w_fill();
                                                ui.text(tsum.artist_text.clone()).text_sm().text_color(muted_fg).truncate().w_fill();
                                            });
                                        }
                                        _ => {
                                            let text = cell_text(spec.id, tsum);
                                            let mut e = ui.text(text).w_fill().truncate();
                                            if spec.id == ColumnId::Title {
                                                e = e.text_color(title_color);
                                            } else {
                                                e = e.text_sm().text_color(if missing { muted_fg } else { fg });
                                            }
                                            if spec.id.is_right_aligned() {
                                                // 数值列也用制表数字但统一左对齐，与表头文字起始位置一致
                                                e = e.tabular_nums(true);
                                            }
                                            drop(e);
                                        }
                                    }
                                });

                            }
                        });
                    if r.clicked() {
                        clicked = Some(i);
                    }
                    if r.double_clicked() {
                        double = Some(i);
                    }
                    ui.context_menu(&r).children(|ui| {
                        if ui.menu_item(tr(Key::Play)).clicked() {
                            menu_action = Some(MenuAction::Play(i));
                        }
                        if ui.menu_item(tr(Key::PlayNext)).clicked() {
                            menu_action = Some(MenuAction::PlayNext(i));
                        }
                        ui.menu_separator();
                        if ui.menu_item(tr(Key::Edit)).clicked() {
                            menu_action = Some(MenuAction::Edit(i));
                        }
                        if is_normal {
                            if ui.menu_item(tr(Key::RemoveFromPlaylist)).clicked() {
                                menu_action = Some(MenuAction::Remove(i));
                            }
                        }
                        if ui.menu_item(tr(Key::ShowInFinder)).clicked() {
                            menu_action = Some(MenuAction::RevealInFinder(i));
                        }
                        if ui.menu_item(tr(Key::Delete)).danger().clicked() {
                            menu_action = Some(MenuAction::Trash(i));
                        }
                    });
                    if is_normal && !missing && self.ui_settings.sort.is_none() {
                        let _ = ui.drag_source(&r, || TrackDrag { from: row.index, track_id: row.track.id });
                    }
                    if is_normal && self.ui_settings.sort.is_none() {
                        if let Some(d) = ui.drop_target::<TrackDrag>(&r).drop() {
                            drop_move = Some((d.from, row.index));
                        }
                    }
                });
            if list.rect().w > 50.0 {
                self.track_list_rect = Some(list.rect());
            }
            // 只保留当前视口一屏的缩略图，滚动时按需重取（封面线程已有 64px 缓存文件）
            self.thumb_cache.retain(|id, _| visible_thumbs.contains(id));
            self.thumb_requested.retain(|id, _| visible_thumbs.contains(id));
            self.covers.set_embedded_cover_first(self.ui_settings.embedded_cover_first);
            for (tid, key, path) in thumb_reqs {
                let key_s = key.clone();
                if self.thumb_requested.get(&tid).is_none_or(|k| *k != key_s) {
                    self.thumb_requested.insert(tid, key_s);
                    self.covers.request_thumb(tid, key, path);
                }
            }

            // 只在显式跳转（双击封面/底部栏）时把当前播放曲滚进视口：scroll_to_row 已可见时不动，切歌与自动下一首不抢用户滚动位置
            if self.scroll_to_current {
                if let Some(id) = current {
                    if let Some(target) = rows.iter().position(|r| r.track.id == id) {
                        ui.scroll_to_row(&list, target);
                    }
                }
                self.scroll_to_current = false;
            }

            if let Some((from, to)) = drop_move {
                let r = self.library.move_track(pid, from, to);
                if self.report(r).is_some() {
                    self.cached_dirty = true;
                }
            }
            if let Some(act) = menu_action {
                match act {
                    MenuAction::Play(i) => {
                        self.selected_row = Some(i);
                        if is_search {
                            self.play_search_results(i);
                        } else {
                            self.play_playlist(pid, i);
                        }
                    }
                    MenuAction::PlayNext(i) => {
                        self.selected_row = Some(i);
                        let tid = self.cached_tracks[i].track.id;
                        if let Some(session) = &mut self.session {
                            session.insert_after_current(tid);
                        }
                        self.toast(tr(Key::AddedToPlayNext));
                    }
                    MenuAction::Edit(i) => {
                        if let Some(tr) = self.cached_tracks.get(i) {
                            self.open_edit_track(tr.track.id);
                        }
                    }
                    MenuAction::Trash(i) => {
                        if let Some(tr) = self.cached_tracks.get(i) {
                            self.dialogs.push(Dialog::ConfirmTrashFile { id: tr.track.id, file_name: tr.track.title_text.to_string() });
                        }
                    }
                    MenuAction::RevealInFinder(i) => {
                        if let Some(tr) = self.cached_tracks.get(i) {
                            let tid = tr.track.id;
                            let r = self.library.reveal_track_in_finder(tid);
                            if let Err(e) = r {
                                self.toast(tr_fmt(Key::RevealFailed, &[("e", &e)]));
                            }
                        }
                    }
                    MenuAction::Remove(i) => {
                        let idx = self.cached_tracks.get(i).map(|r| r.index).unwrap_or(i);
                        let r = self.library.remove_track_at(pid, idx);
                        if self.report(r).is_some() {
                            self.cached_dirty = true;
                        }
                        self.selected_row = None;
                    }
                }
            }
            if let Some((i, tid)) = row_status_clicked {
                self.selected_row = Some(i);
                // 当前曲目的状态图标就是播放/暂停切换按钮
                if self.current == Some(tid) {
                    self.toggle_play_pause();
                } else if is_search {
                    self.play_search_results(i);
                } else {
                    self.play_playlist(pid, i);
                }
            }
            if let Some(i) = clicked {
                self.selected_row = Some(i);
            }
            if let Some(i) = double {
                self.selected_row = Some(i);
                if is_search {
                    self.play_search_results(i);
                } else {
                    self.play_playlist(pid, i);
                }
            }
        });
    }

    /// 画一列表头行：各列用 Grow 权重（列宽占比）排布，窗口放大/缩小时按比例伸缩；点击列名排序，右缘手柄与右邻列此消彼长调宽。
    fn header_row(&mut self, ui: &mut Ui<'_>, visible_cols: &[ColumnSpec]) {
        let t = ui.theme();
        let mut col_drop: Option<(ColumnId, ColumnId)> = None;
        let mut sort_click: Option<ColumnId> = None;
        let mut cell_resps: Vec<cpui::Response> = Vec::new();
        let mut resize_start: Option<(ColumnId, f32)> = None;
        let mut measured_cells: Vec<(ColumnId, f32)> = Vec::with_capacity(visible_cols.len());

        for spec in visible_cols.iter() {
            let id = spec.id;
            let w = spec.width.max(1.0);
            let current_sort = self.ui_settings.sort.filter(|s| s.column == id);
            let active_handle = self.col_resize_drag.as_ref().is_some_and(|(cid, _, _)| *cid == id);
            let (_, outer_resp) = ui.row().w(Sizing::Grow(w)).min_w(0).h_fill().items_center().px(4).children_with_response(|ui| {
                let label = match current_sort {
                    Some(s) if s.descending => format!("{} ↓", id.label()),
                    Some(_) => format!("{} ↑", id.label()),
                    None => id.label().to_string(),
                };
                let (_, r) = ui
                    .row()
                    .w(Sizing::Grow(1.0))
                    .min_w(0)
                    .h_fill()
                    .items_center()
                    .children_with_response(|ui| {
                        let txt = ui.text(label).text_sm().text_color(if current_sort.is_some() { t.foreground } else { t.muted_foreground }).truncate();
                        drop(txt);
                    });
                let resizing_active = self.col_resize_drag.is_some();
                if id.sortable() {
                    if r.clicked() && !resizing_active {
                        sort_click = Some(id);
                    }
                    cell_resps.push(r.clone());
                    // 前两列（状态/封面）固定不动；调宽进行中也不触发列换序拖拽
                    if !resizing_active && id != ColumnId::Status {
                        let _ = ui.drag_source(&r, || ColumnDrag { id });
                        if let Some(d) = ui.drop_target::<ColumnDrag>(&r).drop() {
                            col_drop = Some((d.id, id));
                        }
                    }
                } else {
                    cell_resps.push(r.clone());
                }

                // 列宽手柄：平时透明不画竖线；无 tooltip、无双击重置
                let hr = ui
                    .button("")
                    .ghost()
                    .w(8)
                    .aria_label(tr_fmt(Key::AriaResizeColumn, &[("column", id.label())]))
                    .aria_role(cpui::accesskit::Role::Splitter)
                    .response();
                if active_handle || hr.pressed() || hr.hovered() {
                    ui.set_cursor(CursorIcon::ResizeColumn);
                }
                if hr.pressed() && self.col_resize_drag.is_none() {
                    if let Some((px, _)) = ui.pointer() {
                        resize_start = Some((id, px));
                    }
                }
            });
            measured_cells.push((id, outer_resp.rect().w));
        }

        for r in &cell_resps {
            self.header_context_menu(ui, r);
        }
        self.header_col_drop = col_drop;
        if let Some(id) = sort_click {
            let next = match self.ui_settings.sort.filter(|s| s.column == id) {
                None => Some(TrackSort { column: id, descending: false }),
                Some(s) if !s.descending => Some(TrackSort { column: id, descending: true }),
                // 第三次点击回到列表默认顺序（普通列表恢复手动顺序）
                Some(_) => None,
            };
            self.ui_settings.sort = next;
            self.cached_dirty = true;
            self.mark_session_dirty();
        }

        if let Some((id, px)) = resize_start {
            // 以当前屏幕各列真实像素宽度作为基准，拖动中按像素差计算后换算成比例权重写回
            self.col_resize_base = self.col_resize_base_from_measured(&measured_cells);
            let w0 = self.col_resize_base.iter().find(|c| c.id == id).map(|c| c.width).unwrap_or(100.0);
            self.col_resize_drag = Some((id, px, w0));
            self.mark_session_dirty();
        }

        if let Some((id, start_x, start_w)) = self.col_resize_drag {
            if ui.input().down {
                if let Some((px, _)) = ui.pointer() {
                    let base = self.col_resize_base.clone();
                    self.resize_columns_with_widths(id, start_w + (px - start_x), &base);
                    self.mark_session_dirty();
                }
            } else {
                self.col_resize_drag = None;
                self.col_resize_base.clear();
            }
        }
    }

    fn col_resize_base_from_measured(&self, measured: &[(ColumnId, f32)]) -> Vec<ColumnSpec> {
        measured
            .iter()
            .map(|(id, w)| ColumnSpec { id: *id, width: *w, visible: true })
            .collect()
    }

    fn header_context_menu(&mut self, ui: &mut Ui<'_>, header_resp: &cpui::Response) {
        let mut toggle: Option<ColumnId> = None;
        let mut reset = false;
        ui.context_menu(header_resp).children(|ui| {
            ui.text(tr(Key::ShowColumns)).text_sm().muted();
            for col_id in ColumnId::ALL {
                let visible = self.ui_settings.columns.iter().find(|c| c.id == col_id).map(|c| c.visible).unwrap_or(false);
                if ui.menu_item(col_id.label()).checked(visible).clicked() {
                    toggle = Some(col_id);
                }
            }
            ui.menu_separator();
            if ui.menu_item(tr(Key::ResetColumns)).clicked() {
                reset = true;
            }
        });
        if let Some(col_id) = toggle {
            self.ui_settings.sanitize_columns();
            if let Some(c) = self.ui_settings.columns.iter_mut().find(|c| c.id == col_id) {
                c.visible = !c.visible;
            }
            self.ui_settings.sanitize_columns();
            self.mark_session_dirty();
        }
        if reset {
            self.ui_settings.columns = default_columns();
            self.col_resize_drag = None;
            self.mark_session_dirty();
        }
    }

    // ------------------------------------------------------------ 右栏

    fn now_playing(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        ui.column().fill().bg(t.background).children(|ui| {
            let track = self.current_meta.clone();
            // 封面与曲目信息固定不滚，整块作为拖窗区；歌词区不参与拖窗，避免抢占点击与滚轮
            ui.column().w_fill().p(16).gap(10).items_center().drag_window().children(|ui| {
                let (_, cover_resp) = ui
                    .container(
                        Style::column()
                            .w_fill()
                            .aspect_ratio(1.0)
                            .overflow_hidden()
                            .rounded(t.radius_lg)
                            .bg(t.muted)
                            .items_center()
                            .justify_center(),
                    )
                    .children_with_response(|ui| {
                        if let Some(bmp) = &self.cover_bitmap {
                            // 用百分比而非 Fill：主轴上的 Grow 不会低于内容尺寸，512px 封面会把高度撑成 512 并纵向拉长
                            ui.image(bmp).alt(tr(Key::Cover)).w(Sizing::Percent(1.0)).h(Sizing::Percent(1.0));
                        } else {
                            ui.icon(IconName::MusicNote);
                        }
                    });
                if cover_resp.pressed() {
                    ui.drag_window();
                }
                if cover_resp.double_clicked() {
                    self.jump_to_now_playing();
                }

                let (title, artist_line) = match &track {
                    Some(tr) => {
                        let title = library::display_title(tr);
                        let line = match (tr.artist.clone().filter(|s| !s.is_empty()), tr.album.clone().filter(|s| !s.is_empty())) {
                            (Some(a), Some(al)) => format!("{a} · {al}"),
                            (Some(a), None) => a,
                            (None, Some(al)) => al,
                            (None, None) => String::new(),
                        };
                        (title, line)
                    }
                    None => (String::new(), String::new()),
                };
                if !title.is_empty() {
                    ui.heading(title).text_align(Align::Center).line_clamp(2);
                }
                if !artist_line.is_empty() {
                    ui.text(artist_line).text_sm().muted().text_align(Align::Center).truncate().w_fill();
                }
            });
            ui.separator();

            // 歌词滚动区：占满剩余高度，当前行自动居中只发生在这里面
            let mut lyric_seek: Option<u64> = None;
            let mut active_lyric_rect: Option<cpui::Rect> = None;
            let mut cur_line_opt: Option<usize> = None;
            let (_, lyrics_scroll) = ui.scroll().fill().children_with_response(|ui| {
                ui.column().w_fill().px(16).gap(8).items_center().children(|ui| {
                    match &self.lyrics {
                        LyricsDoc::Empty => {
                            ui.column().w_fill().p(24).items_center().children(|ui| {
                                ui.text(tr(Key::NoLyrics)).muted().text_sm();
                            });
                        }
                        LyricsDoc::Plain { lines } => {
                            ui.column().w_fill().py(8).gap(6).items_center().children(|ui| {
                                for line in lines {
                                    ui.text(line).text_align(Align::Center);
                                }
                            });
                        }
                        LyricsDoc::Timed { lines } => {
                            let cur = self.current_lyric_line;
                            cur_line_opt = cur;
                            let mut line_resps: Vec<(usize, cpui::Response)> = Vec::new();
                            // 所有歌词行统一行高（按激活行字号）：切换激活行只变字形不改行高，滚动布局才不抖
                            let lyric_line_h = t.text_size(t.font_size + 4.0) + 4.0;
                            // 上下留白约半屏，让第 1 行与最后 1 行也能滚到正中间
                            ui.column().w_fill().gap(12).py(160).children(|ui| {
                                for (li, line) in lines.iter().enumerate() {
                                    let is_current = cur == Some(li);
                                    let (_, resp) = ui
                                        .row()
                                        .w_fill()
                                        .items_center()
                                        .rounded(t.radius_sm)
                                        .hover(|s| s.bg(t.muted))
                                        .children_with_response(|ui| {
                                            ui.column().w_fill().gap(2).items_center().children(|ui| {
                                                for (k, text) in line.texts.iter().enumerate() {
                                                    let text_color = if is_current {
                                                        t.foreground
                                                    } else {
                                                        t.muted_foreground
                                                    };
                                                    let mut el = ui.text(text).text_align(Align::Center).text_color(text_color).line_height(lyric_line_h);
                                                    if is_current {
                                                        el = el.text_size(t.font_size + 4.0).font_semibold();
                                                    } else if k > 0 {
                                                        el = el.text_sm();
                                                    }
                                                }
                                            });
                                        });
                                    if resp.clicked() {
                                        lyric_seek = Some(line.time_ms);
                                    }
                                    line_resps.push((li, resp));
                                }
                            });
                            active_lyric_rect = line_resps.into_iter().find(|(li, _)| Some(*li) == cur).map(|(_, r)| r.rect());
                        }
                    }
                });
            });
            // 当前歌词行变化时把它滚到视口正中（首尾行由于 padding 也能居中；offset 超出范围由框架夹紧）
            if self.scrolled_lyric_line != self.current_lyric_line {
                if let (Some(rect), Some(li)) = (active_lyric_rect, cur_line_opt) {
                    if self.current_lyric_line == Some(li) {
                        let viewport_h = ui.scroll_metrics(&lyrics_scroll).map(|m| m.viewport).unwrap_or(lyrics_scroll.rect().h);
                        let cur_offset = ui.scroll_offset(&lyrics_scroll);
                        let row_center_offset = cur_offset + (rect.y - lyrics_scroll.rect().y) + rect.h / 2.0;
                        let target_offset = row_center_offset - viewport_h / 2.0;
                        ui.set_scroll_offset(&lyrics_scroll, target_offset);
                    }
                }
                self.scrolled_lyric_line = self.current_lyric_line;
            }
            if let Some(ms) = lyric_seek {
                // 歌词行自带开始时间戳，点击即跳到该时间；未播放时也会把进度定位到这里并恢复对应歌词高亮
                self.seek_to(ms);
            }
        });
    }

    // ------------------------------------------------------------ 底部传输条

    fn transport_bar(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let has_track = self.current.is_some() && self.audio_fatal.is_none();
        let playing = self.state == PlaybackState::Playing;
        let dur = self.duration_ms.max(1) as f64;
        let mut next_clicked = false;
        let mut prev_clicked = false;
        let mut stop_clicked = false;
        let mut play_clicked = false;
        let mut mode_clicked = false;
        let mut mute_clicked = false;
        let mut slider_changed = false;
        let mut seek_release: Option<u64> = None;
        let mut vol_changed = false;
        let mut vol_val = self.volume as f64;
        let mut control_rects: Vec<cpui::Rect> = Vec::new();

        let mut frac: f64 = if let Some(seeking) = self.seeking {
            seeking as f64
        } else {
            (self.position_ms as f64 / dur).clamp(0.0, 1.0)
        };

        let mode = self.play_mode();
        let mode_icon = match mode {
            PlayMode::Sequential | PlayMode::RepeatOne | PlayMode::RepeatAll => IconName::Repeat,
            PlayMode::Shuffle => IconName::Shuffle,
        };
        let mode_tip = mode.label();
        // 顺序播放和单曲循环需要自定义矢量图标；歌单重复/随机直接复用内置图标
        let custom_mode_icon = match mode {
            PlayMode::Sequential => Some(draw_sequential_icon as fn(&mut cpui::Painter<'_>, cpui::Color, f32)),
            PlayMode::RepeatOne => Some(draw_repeat_one_icon as fn(&mut cpui::Painter<'_>, cpui::Color, f32)),
            _ => None,
        };

        ui.separator();
        let (_, bar_resp) = ui
            .row()
            .w_fill()
            .h(64)
            .items_center()
            .px(14)
            .gap(8)
            .bg(t.background)
            .children_with_response(|ui| {
                let r = ui.button(tr(Key::Previous)).icon(IconName::SkipBack).ghost().icon_only().tooltip(tr(Key::Previous)).disabled(!has_track).response();
                control_rects.push(r.rect());
                if r.clicked() {
                    prev_clicked = true;
                }
                let r = ui
                    .button(if playing { tr(Key::Pause) } else { tr(Key::Play) })
                    .icon(if playing { IconName::Pause } else { IconName::Play })
                    .primary()
                    .icon_only()
                    .tooltip(if playing { tr(Key::Pause) } else { tr(Key::Play) })
                    .disabled(!has_track)
                    .response();
                control_rects.push(r.rect());
                if r.clicked() {
                    play_clicked = true;
                }
                let r = ui.button(tr(Key::Next)).icon(IconName::SkipForward).ghost().icon_only().tooltip(tr(Key::Next)).disabled(!has_track).response();
                control_rects.push(r.rect());
                if r.clicked() {
                    next_clicked = true;
                }
                let r = ui.button(tr(Key::Stop)).icon(IconName::Stop).ghost().icon_only().tooltip(tr(Key::Stop)).disabled(!has_track).response();
                control_rects.push(r.rect());
                if r.clicked() {
                    stop_clicked = true;
                }
                ui.text(Self::format_time(self.position_ms)).text_sm().tabular_nums(true);
                let s = ui.slider(&mut frac, 0.0..=1.0).w(Sizing::Grow(1.0)).aria_label(tr(Key::PlaybackProgress)).disabled(!has_track).response();
                control_rects.push(s.rect());
                if s.changed() {
                    slider_changed = true;
                }
                if s.released() {
                    seek_release = Some((frac * dur) as u64);
                }
                ui.text(Self::format_time(self.duration_ms)).text_sm().muted().tabular_nums(true);

                // 播放模式纯图标按钮：文字仅出现在 tooltip 与无障碍标签中；顺序播放与单曲循环用矢量绘制，其余复用内置图标
                if let Some(draw_mode_icon) = custom_mode_icon {
                    // 图标与普通图标按钮同尺寸（字号 + 2），路径按该尺寸缩放绘制；顺序播放与单曲循环靠矢量图标区分
                    let icon_px = t.font_size + 2.0;
                    let mb = ui.container(Style::stack().size(t.control_height, t.control_height).center()).children_with_response(|ui| {
                        // 底层用原生 button 承载悬停底色、键盘焦点与点击，宽度铺满控件区以免边缘点击落空；上层被动 canvas 只画矢量图标
                        let b = ui.button("").ghost().icon_only().w(t.control_height).aria_label(mode.label()).tooltip(mode_tip).response();
                        ui.canvas(icon_px, icon_px).pointer_events_none().paint(|p| {
                            draw_mode_icon(p, t.foreground, icon_px);
                        });
                        b
                    }).0;
                    control_rects.push(mb.rect());
                    if mb.clicked() {
                        mode_clicked = true;
                    }
                } else {
                    let r = ui
                        .button(mode.label())
                        .icon(mode_icon)
                        .ghost()
                        .icon_only()
                        .aria_label(mode.label())
                        .tooltip(mode_tip)
                        .response();
                    control_rects.push(r.rect());
                    if r.clicked() {
                        mode_clicked = true;
                    }
                }

                // 音量
                let r = ui
                    .button(if self.muted { tr(Key::Unmute) } else { tr(Key::Mute) })
                    .icon(if self.muted { IconName::VolumeOff } else { IconName::VolumeHigh })
                    .ghost()
                    .icon_only()
                    .tooltip(if self.muted { tr(Key::Unmute) } else { tr(Key::Mute) })
                    .response();
                control_rects.push(r.rect());
                if r.clicked() {
                    mute_clicked = true;
                }
                let vs = ui.slider(&mut vol_val, 0.0..=100.0).step(1.0).w(100).aria_label(tr(Key::Volume)).response();
                control_rects.push(vs.rect());
                if vs.changed() {
                    vol_changed = true;
                }
            });

        // 底部栏空白区：按住拖动窗口；双击跳回正在播放的来源歌单并滚动到当前曲目（不触发窗口最大化）
        let bar_rect = bar_resp.rect();
        let on_bar_blank = ui
            .pointer()
            .is_some_and(|(px, py)| bar_rect.contains(px, py) && !control_rects.iter().any(|r| r.contains(px, py)));
        if ui.input().pressed && on_bar_blank {
            ui.drag_window();
        }
        if bar_resp.double_clicked() && on_bar_blank {
            self.jump_to_now_playing();
        }

        if mode_clicked {
            self.cycle_play_mode();
        }
        if play_clicked {
            self.toggle_play_pause();
        }
        if stop_clicked {
            self.stop();
        }
        if next_clicked {
            self.next_track();
        }
        if prev_clicked {
            self.prev_track();
        }
        if slider_changed {
            self.seeking = Some(frac as f32);
            self.position_ms = (frac * dur) as u64;
            self.sync_lyric_line();
        }
        if let Some(ms) = seek_release {
            self.seeking = None;
            self.seek_to(ms);
        }
        if vol_changed {
            self.set_volume(vol_val.round().clamp(0.0, 100.0) as u8);
        }
        if mute_clicked {
            self.toggle_mute();
        }
    }

    /// 打开「编辑文件名与标签」对话框：从完整 Track 预填字段。
    fn open_edit_track(&mut self, track_id: i64) {
        let Some(t) = self.library.track(track_id) else { return };
        let original_stem = PathBuf::from(&t.file_name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| t.file_name.clone());
        let mut entries = self.library.read_tag_entries(track_id);
        let initial_keys: Vec<String> = entries.iter().map(|e| e.key.clone()).collect();
        // 文件暂时没有标签时也放上常用键空行；常用键统一排在最前，方便直接编辑
        for (k, v) in [("Title", &t.title), ("Artist", &t.artist), ("Album", &t.album)] {
            if !entries.iter().any(|e| e.key.eq_ignore_ascii_case(k)) {
                if let Some(val) = v {
                    entries.push(crate::ports::TagEntry { key: k.to_string(), value: val.clone() });
                }
            }
        }
        let rank = |k: &str| match k.to_ascii_lowercase().as_str() {
            "title" => 0, "artist" => 1, "album" => 2, "albumartist" => 3,
            "genre" => 4, "year" => 5, "tracknumber" => 6, "discnumber" => 7, "lyrics" => 8,
            _ => 9,
        };
        entries.sort_by_key(|e| rank(&e.key));
        if entries.is_empty() {
            entries.push(crate::ports::TagEntry { key: "Title".into(), value: String::new() });
            entries.push(crate::ports::TagEntry { key: "Artist".into(), value: String::new() });
        }
        let draft = TrackEditDraft {
            track_id,
            stem: original_stem.clone(),
            initial_keys,
            entries,
            new_key: String::new(),
            new_value: String::new(),
        };
        self.dialogs.push(Dialog::EditTrack(draft));
    }
}


fn draft_from_rule(id: Option<i64>, name: &str, rule: &Rule) -> SmartDraft {
    let mut conditions: Vec<DraftCondition> = rule.conditions.iter().map(DraftCondition::from_condition).collect();
    if conditions.is_empty() {
        conditions.push(DraftCondition::new(Field::Title));
    }
    SmartDraft {
        id,
        name: name.to_string(),
        match_logic: rule.match_logic,
        conditions,
        sort_field: rule.sort.field,
        sort_dir: rule.sort.direction,
        limit_enabled: rule.limit.is_some(),
        limit: rule.limit.unwrap_or(50),
    }
}

impl SmartDraft {
    fn to_rule(&self) -> Rule {
        Rule {
            version: 1,
            match_logic: self.match_logic,
            conditions: self.conditions.iter().filter_map(|c| c.to_condition().ok()).collect(),
            sort: Sort { field: self.sort_field, direction: self.sort_dir },
            limit: if self.limit_enabled && self.limit > 0 { Some(self.limit) } else { None },
        }
    }

    fn name_error(&self) -> Option<&'static str> {
        if self.name.trim().is_empty() {
            Some(tr(Key::ErrPlaylistName))
        } else {
            None
        }
    }
    fn conditions_error(&self) -> Option<&'static str> {
        if self.conditions.is_empty() {
            Some(tr(Key::ErrAtLeastOneCondition))
        } else if self.conditions.iter().any(|c| c.to_condition().is_err()) {
            Some(tr(Key::ErrFixConditions))
        } else {
            None
        }
    }
    fn can_save(&self) -> bool {
        self.name_error().is_none() && self.conditions_error().is_none()
    }
}

impl<A: AudioPort, L: LibraryPort, C: CoverPort> MusicApp<A, L, C> {
    fn dialogs_ui(&mut self, ui: &mut Ui<'_>) {
        let top = self.dialogs.last().cloned();
        let Some(top) = top else { return };
        match top {
            Dialog::PlaylistName { id, mut kind, mut name } => {
                ui.open_dialog(DIALOG_PLAYLIST_NAME);
                if ui.dialog_dismissed(DIALOG_PLAYLIST_NAME) {
                    self.dialogs.pop();
                    return;
                }
                let title = match (id, kind) {
                    (None, _) => tr(Key::NewPlaylist),
                    (Some(_), _) => tr(Key::RenamePlaylistTitle),
                };
                let mut smart_draft = self.new_playlist_smart_draft.clone();
                smart_draft.name = name.clone();
                let mut confirm = false;
                let mut cancel = false;
                ui.dialog(DIALOG_PLAYLIST_NAME).title(title).children(|ui| {
                    ui.column().w_fill().gap(10).children(|ui| {
                        if id.is_none() {
                            ui.segmented(&mut kind).aria_label(tr(Key::AriaPlaylistKind)).children(|g| {
                                g.item(PlaylistKind::Normal, tr(Key::PlaylistKindNormal));
                                g.item(PlaylistKind::Smart, tr(Key::PlaylistKindSmart));
                            });
                        }
                        ui.field(tr(Key::Name)).children(|ui| {
                            ui.text_input(&mut name).placeholder(tr(Key::PlaylistName)).aria_label(tr(Key::PlaylistName)).autofocus().w_fill();
                        });
                        smart_draft.name = name.clone();
                        if kind == PlaylistKind::Smart {
                            self.smart_rule_fields(ui, &mut smart_draft, false);
                        }
                        let valid = if kind == PlaylistKind::Smart { smart_draft.can_save() } else { !name.trim().is_empty() };
                        ui.row().w_fill().gap(8).justify_end().children(|ui| {
                            if ui.button(tr(Key::Cancel)).outline().clicked() {
                                cancel = true;
                            }
                            if ui.button(tr(Key::Save)).primary().disabled(!valid).clicked() {
                                confirm = true;
                            }
                        });
                    });
                });
                self.new_playlist_smart_draft = smart_draft.clone();
                if let Some(Dialog::PlaylistName { name: n, kind: k, .. }) = self.dialogs.last_mut() {
                    *n = name.clone();
                    *k = kind;
                }
                if cancel {
                    ui.close_dialog(DIALOG_PLAYLIST_NAME);
                    self.dialogs.pop();
                } else if confirm {
                    ui.close_dialog(DIALOG_PLAYLIST_NAME);
                    self.dialogs.pop();
                    let trimmed = name.trim().to_string();
                    match id {
                        Some(pid) => {
                            let r = self.library.rename_playlist(pid, &trimmed);
                            if self.report(r).is_some() {
                                self.cached_dirty = true;
                            }
                        }
                        None => {
                            let r = self.library.create_playlist(&trimmed, kind).and_then(|pid| {
                                if kind == PlaylistKind::Smart {
                                    self.library.save_rule(pid, &smart_draft.to_rule())?;
                                }
                                Ok(pid)
                            });
                            if let Some(pid) = self.report(r) {
                                self.playlist_id = Some(pid);
                                self.cached_dirty = true;
                            }
                        }
                    }
                }
            }
            Dialog::SmartEditor(mut draft) => {
                ui.open_dialog(DIALOG_SMART);
                if ui.dialog_dismissed(DIALOG_SMART) {
                    self.dialogs.pop();
                    return;
                }
                let mut confirm = false;
                let mut cancel = false;
                ui.dialog(DIALOG_SMART).title(tr(Key::EditSmartTitle)).children(|ui| {
                    ui.column().w_fill().gap(10).children(|ui| {
                        ui.field(tr(Key::Name)).children(|ui| {
                            ui.text_input(&mut draft.name).placeholder(tr(Key::PlaylistName)).aria_label(tr(Key::PlaylistName)).autofocus().w_fill();
                        });
                        self.smart_rule_fields(ui, &mut draft, true);
                        ui.row().w_fill().gap(8).justify_end().children(|ui| {
                            if ui.button(tr(Key::Cancel)).outline().clicked() {
                                cancel = true;
                            }
                            if ui.button(tr(Key::Save)).primary().disabled(!draft.can_save()).clicked() {
                                confirm = true;
                            }
                        });
                    });
                });
                if let Some(Dialog::SmartEditor(d)) = self.dialogs.last_mut() {
                    *d = draft.clone();
                }
                if cancel {
                    ui.close_dialog(DIALOG_SMART);
                    self.dialogs.pop();
                } else if confirm {
                    ui.close_dialog(DIALOG_SMART);
                    self.dialogs.pop();
                    if let Some(pid) = draft.id {
                        let rule = draft.to_rule();
                        let name = draft.name.trim().to_string();
                        let r1 = self.library.save_rule(pid, &rule);
                        let r2 = self.library.rename_playlist(pid, &name);
                        self.report(r1.and(r2));
                        self.cached_dirty = true;
                    }
                }
            }
            Dialog::ConfirmDeletePlaylist { id, name } => {
                ui.open_dialog(DIALOG_DELETE_PLAYLIST);
                let resp = ui
                    .alert_dialog(DIALOG_DELETE_PLAYLIST, tr(Key::DeletePlaylistTitle))
                    .description(tr_fmt(Key::DeletePlaylistDesc, &[("name", &name)]))
                    .cancel(tr(Key::Cancel))
                    .confirm(tr(Key::Delete))
                    .danger();
                if resp.confirmed() {
                    self.dialogs.pop();
                    let r = self.library.delete_playlist(id);
                    if self.report(r).is_some() {
                        if self.playlist_id == Some(id) {
                            self.playlist_id = self.library.playlists().first().map(|p| p.playlist.id);
                        }
                        self.cached_dirty = true;
                    }
                } else if ui.dialog_dismissed(DIALOG_DELETE_PLAYLIST) {
                    self.dialogs.pop();
                }
            }
            Dialog::ConfirmRemoveFolder { id, path, count } => {
                ui.open_dialog(DIALOG_REMOVE_FOLDER);
                let resp = ui
                    .alert_dialog(DIALOG_REMOVE_FOLDER, tr(Key::RemoveFolderTitle))
                    .description(tr_n(Key::RemoveFolderDescOne, Key::RemoveFolderDescMany, count, &[("count", &count.to_string()), ("path", &path)]))
                    .cancel(tr(Key::Cancel))
                    .confirm(tr(Key::Remove))
                    .danger();
                if resp.confirmed() {
                    self.dialogs.pop();
                    let r = self.library.remove_folder(id);
                    if self.report(r).is_some() {
                        self.cached_dirty = true;
                    }
                } else if ui.dialog_dismissed(DIALOG_REMOVE_FOLDER) {
                    self.dialogs.pop();
                }
            }
            Dialog::EditTrack(mut d) => {
                ui.open_dialog(DIALOG_EDIT_TRACK);
                if ui.dialog_dismissed(DIALOG_EDIT_TRACK) {
                    self.dialogs.pop();
                    return;
                }
                let mut confirm = false;
                let mut cancel = false;
                let mut remove_idx: Option<usize> = None;
                ui.dialog(DIALOG_EDIT_TRACK).title(tr(Key::EditTrackTitle)).children(|ui| {
                    ui.column().w_fill().gap(10).children(|ui| {
                        ui.row().w_fill().items_center().gap(10).children(|ui| {
                            ui.text(tr(Key::FileName)).text_sm().muted().w(64);
                            ui.text_input(&mut d.stem).placeholder(tr(Key::FileNamePlaceholder)).aria_label(tr(Key::FileName)).autofocus().w_fill();
                        });
                        ui.separator();
                        ui.row().w_fill().items_center().gap(10).children(|ui| {
                            ui.text(tr(Key::TagKeyHeader)).text_sm().muted().w(180);
                            ui.text(tr(Key::TagValueHeader)).text_sm().muted().w(Sizing::Grow(1.0));
                            ui.container(Style::row().w(28)).children(|_| {});
                        });
                        ui.scroll().max_h(300).w_fill().children(|ui| {
                            ui.column().w_fill().gap(6).children(|ui| {
                                for (idx, entry) in d.entries.iter_mut().enumerate() {
                                    ui.row().w_fill().items_center().gap(10).children(|ui| {
                                        ui.text_input(&mut entry.key).placeholder(tr(Key::PlaceholderTagKey)).aria_label(tr_fmt(Key::AriaTagKey, &[("idx", &idx.to_string())])).w(180);
                                        ui.text_input(&mut entry.value).placeholder(tr(Key::PlaceholderTagValue)).aria_label(tr_fmt(Key::AriaTagValue, &[("idx", &idx.to_string())])).w(Sizing::Grow(1.0));
                                        if ui.button(tr(Key::DeleteRow)).icon(IconName::Trash).ghost().small().icon_only().tooltip(tr(Key::DeleteRow)).aria_label(tr_fmt(Key::AriaDeleteTag, &[("idx", &idx.to_string())])).clicked() {
                                            remove_idx = Some(idx);
                                        }
                                    });
                                }
                            });
                        });
                        ui.row().w_fill().items_center().gap(8).children(|ui| {
                            ui.text_input(&mut d.new_key).placeholder(tr(Key::PlaceholderNewTagKey)).aria_label(tr(Key::AriaNewTagKey)).w(180);
                            ui.text_input(&mut d.new_value).placeholder(tr(Key::PlaceholderTagValueShort)).aria_label(tr(Key::AriaNewTagValue)).w(Sizing::Grow(1.0));
                            if ui.button(tr(Key::AddTag)).icon(IconName::Plus).outline().small().aria_label(tr(Key::AddTag)).clicked() && !d.new_key.trim().is_empty() {
                                let k = d.new_key.trim().to_string();
                                if !d.entries.iter().any(|e| e.key.eq_ignore_ascii_case(&k)) {
                                    d.entries.push(crate::ports::TagEntry { key: k, value: d.new_value.trim().to_string() });
                                } else if let Some(e) = d.entries.iter_mut().find(|e| e.key.eq_ignore_ascii_case(&k)) {
                                    e.value = d.new_value.trim().to_string();
                                }
                                d.new_key.clear();
                                d.new_value.clear();
                            }
                        });
                        let valid_stem = crate::files::renamed_path(PathBuf::from("a.mp3").as_path(), &d.stem).is_ok();
                        if !valid_stem {
                            let danger = ui.theme().danger;
                            ui.text(tr(Key::ErrInvalidFileName)).text_sm().text_color(danger);
                        }
                        ui.row().w_fill().gap(8).justify_end().children(|ui| {
                            if ui.button(tr(Key::Cancel)).outline().clicked() {
                                cancel = true;
                            }
                            if ui.button(tr(Key::Save)).primary().disabled(!valid_stem).clicked() {
                                confirm = true;
                            }
                        });
                    });
                });
                if let Some(idx) = remove_idx {
                    if idx < d.entries.len() {
                        d.entries.remove(idx);
                    }
                }
                if let Some(Dialog::EditTrack(cur)) = self.dialogs.last_mut() {
                    *cur = d.clone();
                }
                if cancel {
                    ui.close_dialog(DIALOG_EDIT_TRACK);
                    self.dialogs.pop();
                } else if confirm {
                    ui.close_dialog(DIALOG_EDIT_TRACK);
                    self.dialogs.pop();
                    let removed_keys: Vec<String> = d
                        .initial_keys
                        .iter()
                        .filter(|k| !d.entries.iter().any(|e| e.key.trim().eq_ignore_ascii_case(k.trim())))
                        .cloned()
                        .collect();
                    let tags = TagEdit { entries: d.entries.clone(), removed_keys };
                    let r = self.library.edit_track_file(d.track_id, &d.stem, &tags);
                    if self.report(r).is_some() {
                        self.cached_dirty = true;
                        self.thumb_requested.remove(&d.track_id);
                        self.thumb_cache.remove(&d.track_id);
                        self.cover_for = None;
                        if self.current == Some(d.track_id) {
                            self.ensure_cover_for(d.track_id);
                        }
                        self.toast(tr(Key::SavedFile));
                    }
                }
            }
            Dialog::ConfirmTrashFile { id, file_name } => {
                ui.open_dialog(DIALOG_TRASH_FILE);
                let resp = ui
                    .alert_dialog(DIALOG_TRASH_FILE, tr(Key::DeleteQuestion))
                    .description(tr_fmt(Key::TrashFileDesc, &[("file_name", &file_name)]))
                    .cancel(tr(Key::Cancel))
                    .confirm(tr(Key::Delete))
                    .danger();
                if resp.confirmed() {
                    self.dialogs.pop();
                    let r = self.library.trash_track_file(id);
                    if self.report(r).is_some() {
                        self.cached_dirty = true;
                        self.toast(tr(Key::Trashed));
                    }
                } else if ui.dialog_dismissed(DIALOG_TRASH_FILE) {
                    self.dialogs.pop();
                }
            }
        }
    }

    /// 智能规则编辑的公共字段区（`show_name = false` 时名称由外层对话框管理）。
    fn smart_rule_fields(&mut self, ui: &mut Ui<'_>, draft: &mut SmartDraft, _show_name: bool) {
        let fields: Vec<(Field, &str)> = Field::ALL.iter().map(|f| (*f, f.label())).collect();
        let sort_fields: Vec<(ColumnId, &str)> = ColumnId::ALL
            .iter()
            .filter(|c| c.sortable())
            .map(|c| (*c, c.label()))
            .collect();
        if let Some(e) = draft.name_error() {
            let danger = ui.theme().danger;
            ui.text(e).text_sm().text_color(danger);
        }
        ui.row().items_center().gap(8).children(|ui| {
            ui.text(tr(Key::MatchLabel)).text_sm();
            ui.segmented(&mut draft.match_logic).aria_label(tr(Key::AriaMatchMode)).children(|g| {
                g.item(MatchLogic::All, tr(Key::MatchAll));
                g.item(MatchLogic::Any, tr(Key::MatchAny));
            });
        });
        ui.text(tr(Key::Conditions)).text_sm().muted();
        let mut remove_idx: Option<usize> = None;
        ui.scroll().w_fill().max_h(200).children(|ui| {
            ui.column().w_fill().gap(6).children(|ui| {
                for (ci, cond) in draft.conditions.iter_mut().enumerate() {
                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                        let old_field = cond.field;
                        ui.select(&mut cond.field, &fields).w(130);
                        if cond.field != old_field {
                            let mut fresh = DraftCondition::new(cond.field);
                            if cond.field.is_text() {
                                fresh.text = cond.text.clone();
                            } else if !cond.field.is_time() {
                                fresh.num = cond.num;
                            }
                            *cond = fresh;
                        }
                        let ops: Vec<(Op, &str)> = cond.field.ops().into_iter().map(|o| (o, o.label())).collect();
                        ui.select(&mut cond.op, &ops).w(110);
                        let err = cond.to_condition().err();
                        match cond.op {
                            Op::IsEmpty | Op::IsNotEmpty => {
                                ui.text("—").muted();
                            }
                            Op::InRange => {
                                ui.number_input(&mut cond.lo, -1_000_000..=10_000_000).w(90).aria_label(tr(Key::AriaRangeLow));
                                ui.text(tr(Key::To)).muted();
                                ui.number_input(&mut cond.hi, -1_000_000..=10_000_000).w(90).aria_label(tr(Key::AriaRangeHigh));
                            }
                            Op::WithinDays | Op::BeforeDaysAgo => {
                                ui.number_input(&mut cond.num, 0..=36500).w(90).aria_label(tr(Key::AriaDays));
                                ui.text(tr(Key::DaysUnit)).muted();
                            }
                            _ => {
                                if cond.field.is_text() {
                                    ui.text_input(&mut cond.text).placeholder(tr(Key::PlaceholderText)).aria_label(tr(Key::AriaConditionValue)).w_fill();
                                } else {
                                    ui.number_input(&mut cond.num, -1_000_000..=10_000_000).w(120).aria_label(tr(Key::AriaConditionValue));
                                }
                            }
                        }
                        if let Some(e) = err {
                            let danger = ui.theme().danger;
            ui.text(e).text_sm().text_color(danger);
                        }
                        if ui.button(tr(Key::DeleteCondition)).icon(IconName::Trash).ghost().small().icon_only().tooltip(tr(Key::DeleteCondition)).clicked() {
                            remove_idx = Some(ci);
                        }
                    });
                }
            });
        });
        if let Some(ci) = remove_idx {
            draft.conditions.remove(ci);
        }
        if ui.button(tr(Key::AddCondition)).icon(IconName::Plus).outline().small().clicked() {
            draft.conditions.push(DraftCondition::new(Field::Title));
        }
        if let Some(e) = draft.conditions_error() {
            let danger = ui.theme().danger;
            ui.text(e).text_sm().text_color(danger);
        }
        ui.row().items_center().gap(8).children(|ui| {
            ui.text(tr(Key::SortLabel)).text_sm();
            ui.select(&mut draft.sort_field, &sort_fields).w(130).aria_label(tr(Key::AriaSortField));
            ui.segmented(&mut draft.sort_dir).aria_label(tr(Key::AriaSortDirection)).children(|g| {
                g.item(Direction::Asc, tr(Key::SortAsc));
                g.item(Direction::Desc, tr(Key::SortDesc));
            });
        });
        ui.row().items_center().gap(8).children(|ui| {
            ui.checkbox(&mut draft.limit_enabled, tr(Key::AtMost));
            ui.number_input(&mut draft.limit, 1..=100_000).w(90).aria_label(tr(Key::AriaLimit)).disabled(!draft.limit_enabled);
            ui.text(tr(Key::TracksUnit)).text_sm();
        });
    }

    // ------------------------------------------------------------ 设置主视图（⌘, / 原生菜单进入）

    /// 独立设置小窗口内容：左侧固定导航，右侧「设置 › 当前页」标题与分组卡片；背景与顶栏同主窗口一致融为一体。
    fn settings_window_content(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        ui.row().fill().bg(t.background).drag_window().children(|ui| {
            let insets = ui.title_bar_insets();
            // 左侧导航：与右侧同为 t.background，仅用 1px 细线分隔；顶部让出红绿灯高度
            ui.column().w(180).h_fill().bg(t.background).children(|ui| {
                ui.row().w_fill().h(insets.height.max(20.0)).children(|_| {});
                ui.column().w_fill().px(8).py(8).gap(2).children(|ui| {
                    for tab in SettingsTab::ALL {
                        let selected = self.settings_tab == tab;
                        let r = ui
                            .add(SettingsNavItem { label: tab.label(), icon: tab.icon(), selected })
                            .aria_role(cpui::accesskit::Role::Button)
                            .aria_label(tab.label())
                            .response();
                        if r.clicked() {
                            self.settings_tab = tab;
                        }
                    }
                });
            });
            // 中间 1px 分隔线
            ui.container(Style::column().w(1).h_fill().bg(t.border)).children(|_| {});

            // 右侧内容区：顶部面包屑「设置 › 当前页」，下方分组卡片
            let tab = self.settings_tab;
            ui.column().fill().min_w(0).h_fill().bg(t.background).children(|ui| {
                // 顶部标题行与主窗口表头同样 44 高、纯背景色，去掉突兀的横线
                ui.row().w_fill().h(44).items_center().gap(6).px(20).bg(t.background).children(|ui| {
                    ui.text(tr(Key::Settings)).text_sm().muted();
                    ui.text("›").text_sm().muted();
                    ui.text(tab.label()).text_sm();
                });
                ui.scroll().fill().children(|ui| {
                    ui.column().w_fill().px(20).py(16).gap(16).children(|ui| {
                        match tab {
                            SettingsTab::General => {
                                ui.text(tr(Key::SettingsTabGeneral)).text_sm().muted();
                                ui.container(Style::column().w_fill().p(14).gap(12).rounded(t.radius_lg).bg(t.surface).border(1, t.border)).children(|ui| {
                                    ui.row().w_fill().items_center().gap(12).children(|ui| {
                                        ui.column().w(Sizing::Grow(1.0)).gap(4).children(|ui| {
                                            ui.text(tr(Key::Language));
                                            ui.text(tr(Key::LanguageDesc)).text_sm().muted();
                                        });
                                        let options = [(Language::ZhCn, Language::ZhCn.label()), (Language::En, Language::En.label())];
                                        if ui.select(&mut self.ui_settings.language, &options).w(140).aria_label(tr(Key::Language)).changed() {
                                            let lang = self.ui_settings.language;
                                            i18n::set_language(lang);
                                            ui.set_locale(lang.locale());
                                            ui.set_title(tr(Key::Settings));
                                            crate::macos_menu::update_menu_language(lang);
                                            self.mark_session_dirty();
                                        }
                                    });
                                    ui.row().w_fill().items_center().gap(12).children(|ui| {
                                        ui.column().w(Sizing::Grow(1.0)).gap(4).children(|ui| {
                                            ui.text(tr(Key::Shortcuts));
                                            ui.text(tr(Key::ShortcutsDesc)).text_sm().muted();
                                        });
                                    });
                                });
                            }
                            SettingsTab::Appearance => {
                                ui.text(tr(Key::ThemeSection)).text_sm().muted();
                                ui.container(Style::column().w_fill().p(14).gap(12).rounded(t.radius_lg).bg(t.surface).border(1, t.border)).children(|ui| {
                                    ui.row().w_fill().items_center().gap(12).children(|ui| {
                                        ui.column().w(Sizing::Grow(1.0)).gap(4).children(|ui| {
                                            ui.text(tr(Key::AppearanceMode));
                                            ui.text(tr(Key::AppearanceDesc)).text_sm().muted();
                                        });
                                        let theme_changed = ui
                                            .select(&mut self.ui_settings.theme_mode, &[(ThemeMode::Auto, tr(Key::ThemeAuto)), (ThemeMode::Light, tr(Key::ThemeLight)), (ThemeMode::Dark, tr(Key::ThemeDark))])
                                            .w(140)
                                            .aria_label(tr(Key::AppearanceMode))
                                            .changed();
                                        if theme_changed {
                                            self.applied_theme_state = None;
                                            self.mark_session_dirty();
                                        }
                                    });
                                    let mut dyn_accent = self.ui_settings.dynamic_accent;
                                    if setting_switch_row(ui, tr(Key::DynamicAccentTitle), tr(Key::DynamicAccentDesc), tr(Key::DynamicAccentAria), &mut dyn_accent) {
                                        self.ui_settings.dynamic_accent = dyn_accent;
                                        if !dyn_accent {
                                            self.bg_seed = None;
                                        } else if let Some(b) = &self.cover_bitmap {
                                            let (w, h) = b.size();
                                            self.bg_seed = media::extract_background_color(b.rgba(), w, h);
                                        }
                                        self.applied_theme_state = None;
                                        self.mark_session_dirty();
                                    }
                                    let mut emb_first = self.ui_settings.embedded_cover_first;
                                    if setting_switch_row(ui, tr(Key::EmbeddedFirstTitle), tr(Key::EmbeddedFirstDesc), tr(Key::EmbeddedFirstAria), &mut emb_first) {
                                        self.ui_settings.embedded_cover_first = emb_first;
                                        self.covers.set_embedded_cover_first(emb_first);
                                        self.thumb_cache.clear();
                                        self.thumb_requested.clear();
                                        self.cover_for = None;
                                        self.mark_session_dirty();
                                    }
                                });
                            }
                            SettingsTab::Files => {
                                let folders = self.library.folders();
                                ui.text(tr(Key::MusicFolders)).text_sm().muted();
                                ui.container(Style::column().w_fill().p(14).gap(10).rounded(t.radius_lg).bg(t.surface).border(1, t.border)).children(|ui| {
                                    if folders.is_empty() {
                                        ui.text(tr(Key::NoFoldersHint)).text_sm().muted();
                                    }
                                    let mut remove: Option<(i64, String, usize)> = None;
                                    for f in &folders {
                                        ui.row().w_fill().items_center().gap(8).children(|ui| {
                                            ui.column().w(Sizing::Grow(1.0)).gap(2).children(|ui| {
                                                ui.text(&f.path).truncate();
                                                ui.text(tr_n(Key::IndexedCountOne, Key::IndexedCountMany, f.count, &[("count", &f.count.to_string())])).text_sm().muted();
                                            });
                                            if ui.button(tr_fmt(Key::RemoveFolderButton, &[("path", &f.path)])).icon(IconName::Trash).ghost().small().icon_only().tooltip(tr(Key::Remove)).clicked() {
                                                remove = Some((f.id, f.path.clone(), f.count));
                                            }
                                        });
                                        ui.separator();
                                    }
                                    if let Some((id, path, count)) = remove {
                                        self.dialogs.push(Dialog::ConfirmRemoveFolder { id, path, count });
                                    }
                                    ui.row().w_fill().items_center().gap(10).children(|ui| {
                                        if ui.button(tr(Key::AddMusicFolder)).icon(IconName::FolderPlus).outline().small().clicked() {
                                            ui.show_file_dialog(FILE_DIALOG_FOLDER, FileDialog::open_folder().title(tr(Key::ChooseMusicFolder).to_string()));
                                        }
                                        if ui.button(tr(Key::RescanNow)).icon(IconName::Refresh).ghost().small().clicked() {
                                            let r = self.library.rescan();
                                            if self.report(r).is_some() {
                                                self.toast(tr(Key::ToastRescanning));
                                            }
                                        }
                                    });
                                });
                                ui.text(tr(Key::WatcherNote)).text_sm().muted();
                            }
                            SettingsTab::About => {
                                ui.text(tr(Key::SettingsTabAbout)).text_sm().muted();
                                ui.container(Style::column().w_fill().p(16).gap(8).rounded(t.radius_lg).bg(t.surface).border(1, t.border)).children(|ui| {
                                    ui.text(crate::APP_NAME).font_semibold();
                                    ui.text(tr_fmt(Key::Version, &[("version", env!("CARGO_PKG_VERSION"))])).text_sm().muted();
                                    ui.text(tr(Key::AboutDesc)).text_sm().muted();
                                });
                            }
                        }
                    });
                });
            });
        });
    }

}

fn setting_switch_row(ui: &mut Ui<'_>, label: &str, desc: &str, aria: &str, value: &mut bool) -> bool {
    let mut v = *value;
    let changed = ui.row().w_fill().items_center().gap(12).children(|ui| {
        ui.column().w(Sizing::Grow(1.0)).gap(4).children(|ui| {
            ui.text(label);
            ui.text(desc).text_sm().muted();
        });
        ui.switch(&mut v, "").min_w(44).min_h(24).aria_label(aria).changed()
    });
    if changed {
        *value = v;
    }
    changed
}
