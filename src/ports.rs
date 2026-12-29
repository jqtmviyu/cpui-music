//! 端口定义：界面只通过这些接口与音频引擎、音乐库、封面线程交互。

use std::path::{Path, PathBuf};

use cpui::{Bitmap, Waker};

use crate::audio::{EngineCommand, EngineSnapshot};
use crate::library::{Playlist, PlaylistKind, Rule, Track, TrackSummary};
use crate::media::LyricsDoc;
use crate::session::Session;

/// 左栏的一个播放列表条目及其曲目数。
#[derive(Debug, Clone, PartialEq)]
pub struct PlaylistRow {
    pub playlist: Playlist,
    pub count: usize,
}

/// 音乐文件夹条目。
#[derive(Debug, Clone, PartialEq)]
pub struct FolderRow {
    pub id: i64,
    pub path: String,
    pub count: usize,
}

/// 曲目列表的列标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnId {
    Cover,
    Status,
    Title,
    Artist,
    Album,
    Genre,
    Bitrate,
    SampleRate,
    #[serde(alias = "duration_ms")]
    Duration,
    Year,
    TrackNo,
    PlayCount,
    AddedAt,
    DateCreated,
    DateModified,
    #[serde(alias = "last_played_at")]
    LastPlayed,
    Path,
}

impl ColumnId {
    pub const ALL: [ColumnId; 17] = [
        ColumnId::Cover,
        ColumnId::Status,
        ColumnId::Title,
        ColumnId::Artist,
        ColumnId::Album,
        ColumnId::Genre,
        ColumnId::Bitrate,
        ColumnId::SampleRate,
        ColumnId::Duration,
        ColumnId::Year,
        ColumnId::TrackNo,
        ColumnId::PlayCount,
        ColumnId::AddedAt,
        ColumnId::DateCreated,
        ColumnId::DateModified,
        ColumnId::LastPlayed,
        ColumnId::Path,
    ];

    pub fn label(self) -> &'static str {
        use crate::i18n::{Key, tr};
        match self {
            ColumnId::Cover => tr(Key::ColCover),
            ColumnId::Status => tr(Key::ColStatus),
            ColumnId::Title => tr(Key::ColTitle),
            ColumnId::Artist => tr(Key::ColArtist),
            ColumnId::Album => tr(Key::ColAlbum),
            ColumnId::Genre => tr(Key::ColGenre),
            ColumnId::Bitrate => tr(Key::ColBitrate),
            ColumnId::SampleRate => tr(Key::ColSampleRate),
            ColumnId::Duration => tr(Key::ColDuration),
            ColumnId::Year => tr(Key::ColYear),
            ColumnId::TrackNo => tr(Key::ColTrackNo),
            ColumnId::PlayCount => tr(Key::ColPlayCount),
            ColumnId::AddedAt => tr(Key::ColAddedAt),
            ColumnId::DateCreated => tr(Key::ColDateCreated),
            ColumnId::DateModified => tr(Key::ColDateModified),
            ColumnId::LastPlayed => tr(Key::ColLastPlayed),
            ColumnId::Path => tr(Key::ColPath),
        }
    }

    pub fn default_width(self) -> f32 {
        match self {
            ColumnId::Cover => 52.0,
            ColumnId::Status => 38.0,
            ColumnId::Title => 220.0,
            ColumnId::Artist => 130.0,
            ColumnId::Album => 140.0,
            ColumnId::Genre => 90.0,
            ColumnId::Bitrate => 72.0,
            ColumnId::SampleRate => 80.0,
            ColumnId::Duration => 68.0,
            ColumnId::Year => 60.0,
            ColumnId::TrackNo => 60.0,
            ColumnId::PlayCount => 72.0,
            ColumnId::AddedAt => 110.0,
            ColumnId::DateCreated => 110.0,
            ColumnId::DateModified => 110.0,
            ColumnId::LastPlayed => 110.0,
            ColumnId::Path => 220.0,
        }
    }

    pub fn min_width(self) -> f32 {
        match self {
            ColumnId::Cover => 46.0,
            ColumnId::Status => 32.0,
            _ => 50.0,
        }
    }

    pub fn is_right_aligned(self) -> bool {
        matches!(
            self,
            ColumnId::Bitrate | ColumnId::SampleRate | ColumnId::Duration | ColumnId::Year | ColumnId::TrackNo | ColumnId::PlayCount
        )
    }

    /// 是否支持点击表头排序（状态列和封面列不参与排序）。
    pub fn sortable(self) -> bool {
        !matches!(self, ColumnId::Cover | ColumnId::Status)
    }

    /// 排序 SQL 列名（仅内部白名单枚举，绝不拼接外部输入）。
    pub fn sort_sql_column(self) -> &'static str {
        match self {
            ColumnId::Cover | ColumnId::Status => "id",
            ColumnId::Title => "COALESCE(NULLIF(title, ''), file_name)",
            ColumnId::Artist => "COALESCE(artist, '')",
            ColumnId::Album => "COALESCE(album, '')",
            ColumnId::Genre => "COALESCE(genre, '')",
            ColumnId::Bitrate => "COALESCE(bitrate_kbps, -1)",
            ColumnId::SampleRate => "COALESCE(sample_rate, -1)",
            ColumnId::Duration => "duration_ms",
            ColumnId::Year => "COALESCE(year, -1)",
            ColumnId::TrackNo => "COALESCE(track_no, -1)",
            ColumnId::PlayCount => "play_count",
            ColumnId::AddedAt => "COALESCE(date_added, created_at, added_at)",
            ColumnId::DateCreated => "COALESCE(created_at, 0)",
            ColumnId::DateModified => "COALESCE(modified_at, 0)",
            ColumnId::LastPlayed => "COALESCE(last_played_at, -1)",
            ColumnId::Path => "path",
        }
    }
}

/// 曲目排序键与方向（`column = None` 表示列表自身的默认顺序，例如普通列表手动拖排的位置）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TrackSort {
    pub column: ColumnId,
    pub descending: bool,
}

/// 一列的持久化配置：宽度、是否显示、在表头中的顺序（`order` 用数组顺序表达）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ColumnSpec {
    pub id: ColumnId,
    pub width: f32,
    pub visible: bool,
}

/// 默认列顺序与显隐：状态、封面、标题（内含艺术家两行）、比特率、添加时间、时长。
pub fn default_columns() -> Vec<ColumnSpec> {
    let ordered = std::iter::once(ColumnId::Status)
        .chain(std::iter::once(ColumnId::Cover))
        .chain(ColumnId::ALL.into_iter().filter(|id| !matches!(id, ColumnId::Status | ColumnId::Cover)));
    let mut out: Vec<ColumnSpec> = ordered
        .map(|id| ColumnSpec {
            id,
            width: id.default_width(),
            visible: matches!(id, ColumnId::Status | ColumnId::Cover | ColumnId::Title | ColumnId::Bitrate | ColumnId::AddedAt | ColumnId::Duration),
        })
        .collect();
    // 可见列的 width 存的是 Grow 权重（总和 1000），保证窗口放大缩小时按比例伸缩
    let vis_sum: f32 = out.iter().filter(|c| c.visible).map(|c| c.width).sum();
    for c in &mut out {
        if c.visible {
            c.width = (c.width / vis_sum * 1000.0).round().max(5.0);
        }
    }
    out
}

/// 当前列布局版本：v2 把封面列挪到第二列；v3 改用比例权重并把旧版被撑乱的像素宽度重置为标准比例。
pub const COLUMNS_LAYOUT_VERSION: u32 = 3;

/// 外观模式：跟随系统、浅色、深色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Auto,
    Light,
    Dark,
}

/// 界面窗口、列表列与外观设置（持久化到 settings 表 `ui` 键）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UiSettings {
    pub left_w: f32,
    pub right_w: f32,
    #[serde(default = "default_columns")]
    pub columns: Vec<ColumnSpec>,
    #[serde(default)]
    pub theme_mode: ThemeMode,
    #[serde(default = "default_dynamic_accent")]
    pub dynamic_accent: bool,
    /// 表头列排序（全局，跨播放列表共享）。
    #[serde(default)]
    pub sort: Option<TrackSort>,
    #[serde(default)]
    pub columns_version: u32,
    /// 封面显示优先级：true 优先内嵌封面（无内嵌时找目录封面），false 优先目录封面文件。
    #[serde(default = "default_embedded_cover_first")]
    pub embedded_cover_first: bool,
    /// 界面语言（默认简体中文）。
    #[serde(default)]
    pub language: crate::i18n::Language,
}

fn default_embedded_cover_first() -> bool {
    true
}

fn default_dynamic_accent() -> bool {
    true
}

pub const DEFAULT_LEFT_W: f32 = 220.0;
pub const DEFAULT_RIGHT_W: f32 = 340.0;

impl Default for UiSettings {
    fn default() -> Self {
        UiSettings {
            left_w: DEFAULT_LEFT_W,
            right_w: DEFAULT_RIGHT_W,
            columns: default_columns(),
            theme_mode: ThemeMode::default(),
            dynamic_accent: true,
            sort: None,
            columns_version: COLUMNS_LAYOUT_VERSION,
            embedded_cover_first: true,
            language: crate::i18n::Language::default(),
        }
    }
}

/// 标签键值对：`key` 支持标准标签名（Title/Artist/TBPM 等）或自定义任意键名；`value` 为空字符串时删除该键。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagEntry {
    pub key: String,
    pub value: String,
}

impl Default for TagEntry {
    fn default() -> Self {
        TagEntry { key: String::new(), value: String::new() }
    }
}

/// 标签编辑内容：左 key、右 value 的有序列表（空 value 或列入 removed_keys 均删除该键）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TagEdit {
    pub entries: Vec<TagEntry>,
    /// 在编辑器中被整行删掉、不再出现在 `entries` 里的原始标签键（写入时从文件中移除）。
    pub removed_keys: Vec<String>,
}

impl TagEdit {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.removed_keys.is_empty()
    }
}

impl UiSettings {
    /// 读取持久化列配置并补齐新增列、剔除未知列、夹紧宽度。
    pub fn sanitize_columns(&mut self) {
        let mut clean: Vec<ColumnSpec> = Vec::new();
        for c in std::mem::take(&mut self.columns) {
            if clean.iter().any(|k: &ColumnSpec| k.id == c.id) {
                continue;
            }
            clean.push(ColumnSpec { id: c.id, width: c.width.clamp(c.id.min_width(), 800.0), visible: c.visible });
        }
        for d in default_columns() {
            if !clean.iter().any(|k| k.id == d.id) {
                clean.push(d);
            }
        }
        if clean.iter().all(|c| !c.visible) {
            for c in &mut clean {
                if c.id == ColumnId::Title {
                    c.visible = true;
                }
            }
        }
        self.columns = clean;
        // 旧配置一次性迁移：把封面列挪到状态列后（第二列），其余列保持用户原有顺序
        if self.columns_version < COLUMNS_LAYOUT_VERSION {
            if let Some(pos) = self.columns.iter().position(|c| c.id == ColumnId::Cover) {
                let cover = self.columns.remove(pos);
                let insert_at = self.columns.iter().position(|c| c.id == ColumnId::Status).map(|i| i + 1).unwrap_or(0).min(self.columns.len());
                self.columns.insert(insert_at, cover);
            }
            // v3 起列宽字段存的是 Grow 权重：旧版被拖拽撑乱的像素值（如添加时间 375）按默认宽度比例重置
            if self.columns_version < 3 {
                let vis_sum: f32 = self.columns.iter().filter(|c| c.visible).map(|c| c.id.default_width()).sum();
                for c in &mut self.columns {
                    if c.visible {
                        c.width = (c.id.default_width() / vis_sum.max(1.0) * 1000.0).round().max(5.0);
                    } else {
                        c.width = c.id.default_width();
                    }
                }
            }
            self.columns_version = COLUMNS_LAYOUT_VERSION;
        }
    }
}

/// 音乐库端口：查询索引、发索引命令。
pub trait LibraryPort {
    /// 索引版本号，每次写入递增。
    fn index_gen(&self) -> u64;
    fn playlists(&self) -> Vec<PlaylistRow>;
    /// 某播放列表显示的曲目轻量行；`sort` 为 `None` 时按列表默认顺序（普通列表按手动顺序，其余按标题）。
    fn playlist_tracks(&self, p: &Playlist, sort: Option<TrackSort>) -> Vec<TrackSummary>;
    fn search_tracks(&self, query: &str, sort: Option<TrackSort>) -> Vec<TrackSummary> {
        let _ = (query, sort);
        Vec::new()
    }
    /// 某播放列表的曲目 id 列表（开始播放建队列快照用，只读 id 列）。
    fn playlist_track_ids(&self, p: &Playlist, sort: Option<TrackSort>) -> Vec<i64> {
        self.playlist_tracks(p, sort).into_iter().map(|t| t.id).collect()
    }
    fn track(&self, id: i64) -> Option<Track>;
    fn folders(&self) -> Vec<FolderRow>;
    /// 正在扫描时的 `(已完成, 总数)`，不在扫描时为 `None`。
    fn scanning_progress(&self) -> Option<(usize, usize)> {
        None
    }
    /// 添加音乐文件夹；校验失败（重复/嵌套）返回错误信息。成功后会开始扫描。
    fn add_folder(&mut self, path: &Path) -> Result<(), String>;
    fn remove_folder(&mut self, id: i64) -> Result<(), String>;
    /// 重新扫描全部音乐文件夹。
    fn rescan(&mut self) -> Result<(), String>;
    fn create_playlist(&mut self, name: &str, kind: PlaylistKind) -> Result<i64, String>;
    fn rename_playlist(&mut self, id: i64, name: &str) -> Result<(), String>;
    fn delete_playlist(&mut self, id: i64) -> Result<(), String>;
    fn reorder_playlists(&mut self, ids: &[i64]) -> Result<(), String>;
    fn add_tracks(&mut self, playlist_id: i64, track_ids: &[i64]) -> Result<(), String>;
    fn remove_track_at(&mut self, playlist_id: i64, index: usize) -> Result<(), String>;
    fn move_track(&mut self, playlist_id: i64, from: usize, to: usize) -> Result<(), String>;
    /// 把路径列表转为曲目 id（递归展开目录、过滤音频扩展名）；不在已监听文件夹内时报错。
    fn ensure_tracks(&mut self, paths: &[PathBuf]) -> Result<Vec<i64>, String>;
    fn load_rule(&self, playlist_id: i64) -> Option<Rule>;
    fn save_rule(&mut self, playlist_id: i64, rule: &Rule) -> Result<(), String>;
    fn load_lyrics(&self, track: &Track) -> LyricsDoc;
    fn record_play(&mut self, track_id: i64) -> Result<(), String>;
    fn record_skip(&mut self, track_id: i64) -> Result<(), String>;
    fn load_session(&self) -> Option<Session>;
    fn save_session(&self, session: &Session);
    fn load_ui(&self) -> UiSettings;
    fn save_ui(&self, ui: &UiSettings);
    /// 把文件移动到系统废纸篓（macOS Trash），成功返回新产生的系统通知由监听线程刷新索引。
    fn trash_track_file(&self, _track_id: i64) -> Result<(), String> {
        Err(crate::i18n::tr(crate::i18n::Key::ErrUnsupportedTrash).into())
    }
    /// 重命名文件名（只改文件名主体，不改扩展名）并把内置标签写回音频文件，完成后同步更新索引。
    /// 读取曲目文件当前的标签键值对（含自定义键），供「编辑标签」对话框预填。
    fn read_tag_entries(&self, _track_id: i64) -> Vec<TagEntry> {
        Vec::new()
    }

    fn edit_track_file(&self, _track_id: i64, _new_stem: &str, _tags: &TagEdit) -> Result<(), String> {
        Err(crate::i18n::tr(crate::i18n::Key::ErrUnsupportedEdit).into())
    }
    /// 在系统文件管理器（macOS 访达）中显示并选中该曲目文件。
    fn reveal_track_in_finder(&self, _track_id: i64) -> Result<(), String> {
        Err(crate::i18n::tr(crate::i18n::Key::ErrUnsupportedReveal).into())
    }
    fn set_waker(&self, _w: Waker) {}
    /// 该曲目在库中 `updated_at`，封面缓存键用。
    fn cover_key(&self, track: &Track) -> String {
        format!("{}-{}", track.id, track.updated_at)
    }
}

/// 封面端口：按需请求封面（后台提取、缩放、缓存），轮询取回。
pub trait CoverPort {
    fn request(&mut self, track_id: i64, key: String, path: PathBuf);
    /// 取回已完成的封面：`(track_id, 封面位图或 None)`。
    fn poll(&mut self) -> Vec<(i64, Option<Bitmap>)>;
    /// 请求列表行的小尺寸缩略图（64px），默认与 request 相同或为空实现。
    fn request_thumb(&mut self, track_id: i64, key: String, path: PathBuf) {
        self.request(track_id, key, path);
    }
    fn poll_thumbs(&mut self) -> Vec<(i64, Option<Bitmap>)> {
        Vec::new()
    }
    fn set_waker(&self, _w: Waker) {}
    /// 内嵌封面与文件夹封面图的优先顺序（前端同步设置到封面加载器）。
    fn set_embedded_cover_first(&self, _on: bool) {}
}

/// 音频端口：发命令、读快照。
pub trait AudioPort {
    fn send(&self, cmd: EngineCommand);
    fn snapshot(&self) -> EngineSnapshot;
    /// 取走并清空自上次以来自然结束的曲目与启动失败的曲目。
    fn take_events(&self) -> (Vec<i64>, Vec<(i64, String)>);
    fn set_waker(&self, _w: Waker) {}
}

/// 把 0–100 的音量换算为引擎线性增益（平方感知曲线）。
pub fn gain_for_volume(volume: u8, muted: bool) -> f32 {
    if muted {
        return 0.0;
    }
    let v = (volume.min(100) as f32) / 100.0;
    v * v
}
