//! 界面文案双语表：默认简体中文，可在「设置 → 通用」切换 English。
//!
//! 语言按线程生效（每个测试线程的 App 各自设置，互不干扰），后台线程退回读取最近一次 UI 选择的全局语言。

use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

/// 界面语言。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    ZhCn,
    En,
}

impl Language {
    pub const ALL: [Language; 2] = [Language::ZhCn, Language::En];

    /// 语言名称用自身的文字显示，不随界面语言翻译。
    pub fn label(self) -> &'static str {
        match self {
            Language::ZhCn => "简体中文",
            Language::En => "English",
        }
    }

    /// 框架自带文案（对话框按钮、输入框提示等）跟随的语言。
    pub fn locale(self) -> cpui::Locale {
        match self {
            Language::ZhCn => cpui::Locale::zh_cn(),
            Language::En => cpui::Locale::en(),
        }
    }
}

thread_local! {
    static THREAD_LANG: std::cell::Cell<Option<Language>> = const { std::cell::Cell::new(None) };
}
static GLOBAL_LANG: AtomicU8 = AtomicU8::new(0);

/// 设置当前线程（界面线程）使用的语言，并记录为全局语言供后台线程生成错误信息。
pub fn set_language(lang: Language) {
    THREAD_LANG.with(|c| c.set(Some(lang)));
    GLOBAL_LANG.store(lang as u8, Ordering::Relaxed);
}

pub fn current() -> Language {
    THREAD_LANG.with(|c| c.get()).unwrap_or_else(|| match GLOBAL_LANG.load(Ordering::Relaxed) {
        1 => Language::En,
        _ => Language::ZhCn,
    })
}

macro_rules! messages {
    ($( $key:ident => ($zh:expr, $en:expr) ),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Key { $($key),* }

        impl Key {
            pub const fn text(self) -> (&'static str, &'static str) {
                match self { $(Key::$key => ($zh, $en)),* }
            }
        }
    };
}

messages! {
    // 通用控件
    Cancel => ("取消", "Cancel"),
    Save => ("保存", "Save"),
    Delete => ("删除", "Delete"),
    Rename => ("重命名", "Rename"),
    Edit => ("编辑", "Edit"),
    Remove => ("移除", "Remove"),
    Play => ("播放", "Play"),
    Pause => ("暂停", "Pause"),
    Stop => ("停止", "Stop"),
    Previous => ("上一首", "Previous"),
    Next => ("下一首", "Next"),
    Mute => ("静音", "Mute"),
    Unmute => ("取消静音", "Unmute"),
    Volume => ("音量", "Volume"),
    PlaybackProgress => ("播放进度", "Playback progress"),
    Name => ("名称", "Name"),
    PlaylistName => ("列表名称", "Playlist name"),
    AddMusicFolder => ("添加音乐文件夹…", "Add Music Folder…"),
    ChooseMusicFolder => ("选择音乐文件夹", "Choose Music Folder"),
    AriaPlaylistKind => ("列表类型", "Playlist type"),
    PlaylistKindNormal => ("普通列表", "Normal Playlist"),
    PlaylistKindSmart => ("智能列表", "Smart Playlist"),
    EditSmartTitle => ("编辑智能播放列表", "Edit Smart Playlist"),

    // 播放列表与空状态
    Playlists => ("播放列表", "Playlists"),
    NewPlaylist => ("新建播放列表", "New Playlist"),
    RenamePlaylistTitle => ("重命名播放列表", "Rename Playlist"),
    EditRule => ("编辑规则", "Edit Rules"),
    DefaultNewPlaylist => ("新建播放列表 {n}", "New Playlist {n}"),
    DefaultNewSmartPlaylist => ("新建智能播放列表 {n}", "New Smart Playlist {n}"),
    ScanningShort => ("扫描中 {done}/{total}", "Scanning {done}/{total}"),
    ScanningProgress => ("正在扫描… {done}/{total}", "Scanning… {done}/{total}"),
    ScanningFolders => ("正在扫描音乐文件夹…", "Scanning music folders…"),
    ScanningFoldersDesc => ("曲目入库后会自动出现在这里。", "Tracks will appear here once indexed."),
    DropToAdd => ("松开以添加到「{name}」", "Drop to add to “{name}”"),
    NoPlaylists => ("还没有播放列表", "No playlists yet"),
    NoPlaylistsHint => ("点击左上角的 + 新建播放列表。", "Click + at the top left to create a playlist."),
    NoSmartMatches => ("没有符合规则的曲目", "No tracks match the rules"),
    EmptyLibrary => ("媒体库里还没有曲目", "No tracks in your library yet"),
    EmptyLibraryDesc => ("按 ⌘, 打开设置添加音乐文件夹，或在后台等待扫描完成。", "Press ⌘, to open Settings and add a music folder, or wait for scanning to finish."),
    EmptyPlaylist => ("这个列表还是空的", "This playlist is empty"),
    EmptyPlaylistDesc => ("从 Finder 拖入音频文件，或右键曲目添加到播放列表。", "Drag audio files from Finder, or right-click a track to add it to a playlist."),
    WelcomeTitle => ("欢迎使用 Cpui Music", "Welcome to Cpui Music"),
    WelcomeDesc => ("添加一个音乐文件夹，开始管理你的本地音乐。", "Add a music folder to start managing your local music."),
    BuiltinLibrary => ("媒体库", "Library"),

    // 播放模式
    ModeSequential => ("顺序播放", "Sequential"),
    ModeRepeatOne => ("单曲循环", "Repeat One"),
    ModeShuffle => ("随机播放", "Shuffle"),
    ModeRepeatAll => ("歌单重复", "Repeat All"),

    // 曲目列
    ColCover => ("封面", "Cover"),
    ColStatus => ("状态", "Status"),
    ColTitle => ("标题", "Title"),
    ColArtist => ("艺术家", "Artist"),
    ColAlbum => ("专辑", "Album"),
    ColGenre => ("流派", "Genre"),
    ColBitrate => ("比特率", "Bitrate"),
    ColSampleRate => ("采样率", "Sample Rate"),
    ColDuration => ("时长", "Duration"),
    ColYear => ("年份", "Year"),
    ColTrackNo => ("音轨号", "Track #"),
    ColPlayCount => ("播放次数", "Plays"),
    ColAddedAt => ("添加时间", "Date Added"),
    ColDateCreated => ("创建时间", "Date Created"),
    ColDateModified => ("修改时间", "Date Modified"),
    ColLastPlayed => ("最近播放", "Last Played"),
    ColPath => ("文件路径", "File Path"),
    MissingSuffix => ("{title}（缺失）", "{title} (missing)"),

    // 智能规则字段
    FieldTitle => ("标题", "Title"),
    FieldArtist => ("艺术家", "Artist"),
    FieldAlbum => ("专辑", "Album"),
    FieldAlbumArtist => ("专辑艺术家", "Album Artist"),
    FieldGenre => ("流派", "Genre"),
    FieldYear => ("年份", "Year"),
    FieldDurationMs => ("时长", "Duration"),
    FieldBitrateKbps => ("比特率", "Bitrate"),
    FieldSampleRate => ("采样率", "Sample Rate"),
    FieldTrackNo => ("音轨号", "Track #"),
    FieldFolder => ("文件夹路径", "Folder"),
    FieldAddedAt => ("最近添加", "Date Added"),
    FieldPlayCount => ("播放次数", "Play Count"),
    FieldLastPlayedAt => ("最近播放", "Last Played"),
    FieldSkipCount => ("跳过次数", "Skip Count"),

    // 智能规则操作符
    OpEquals => ("等于", "equals"),
    OpContains => ("包含", "contains"),
    OpNotContains => ("不包含", "doesn't contain"),
    OpGreater => ("大于", "is greater than"),
    OpLess => ("小于", "is less than"),
    OpInRange => ("在范围", "is in range"),
    OpIsEmpty => ("为空", "is empty"),
    OpIsNotEmpty => ("非空", "isn't empty"),
    OpWithinDays => ("在最近 N 天内", "within the last N days"),
    OpBeforeDaysAgo => ("早于 N 天前", "before N days ago"),

    // 曲目列表交互
    CoverThumbAlt => ("封面缩略图", "Cover thumbnail"),
    StatusPlaying => ("播放中状态图标", "Playing status icon"),
    StatusPaused => ("已暂停状态图标", "Paused status icon"),
    PlayNext => ("下一首播放", "Play Next"),
    RemoveFromPlaylist => ("从播放列表移除", "Remove from Playlist"),
    ShowInFinder => ("在访达中显示", "Show in Finder"),
    ShowColumns => ("显示列", "Show Columns"),
    ResetColumns => ("恢复默认列宽与顺序", "Reset Column Widths & Order"),
    AriaResizeColumn => ("调整{column}列宽", "Resize {column} column"),
    Cover => ("封面", "Cover"),
    NoLyrics => ("暂无歌词", "No Lyrics"),

    // 提示信息
    ToastRescanning => ("正在重新扫描…", "Rescanning…"),
    ToastFolderAdded => ("已添加音乐文件夹，开始扫描…", "Music folder added. Scanning…"),
    ToastOpFailed => ("操作失败：{e}", "Operation failed: {e}"),
    ToastFileRemoved => ("文件已被移除：{file_name}", "File removed: {file_name}"),
    UnknownTrack => ("未知曲目", "Unknown track"),
    ToastPlayFailed => ("无法播放：{name}", "Can't play: {name}"),
    ToastNoPlayable => ("没有可播放的曲目", "No playable tracks"),
    ToastNotInView => ("当前曲目不在此列表的当前排序视图中", "The current track isn't in this view under the current sort"),
    ToastSmartNoAdd => ("智能播放列表不能添加曲目", "Tracks can't be added to a smart playlist"),
    ToastAddedOne => ("已添加 1 首到「{name}」", "Added 1 track to “{name}”"),
    ToastAddedMany => ("已添加 {n} 首到「{name}」", "Added {n} tracks to “{name}”"),
    AddedToPlayNext => ("已加入下一首播放", "Added to Play Next"),
    RevealFailed => ("无法在访达中显示：{e}", "Can't reveal in Finder: {e}"),
    SavedFile => ("已保存文件修改", "File changes saved"),
    Trashed => ("已移到废纸篓", "Moved to Trash"),

    // 规则编辑校验
    ErrPlaylistName => ("请输入列表名称", "Please enter a playlist name"),
    ErrAtLeastOneCondition => ("至少添加一个条件", "Add at least one condition"),
    ErrFixConditions => ("请修正标红的条件", "Fix the highlighted conditions"),
    ErrEnterText => ("请输入文本", "Please enter text"),
    ErrNegativeDays => ("天数不能为负", "Days can't be negative"),
    ErrRangeOrder => ("范围下限不能大于上限", "The minimum can't be greater than the maximum"),

    // 对话框
    DeletePlaylistTitle => ("删除播放列表？", "Delete Playlist?"),
    DeletePlaylistDesc => ("删除播放列表「{name}」？规则也会被删除，音乐文件不受影响。", "Delete playlist “{name}”? Its rules will also be deleted; music files are not affected."),
    RemoveFolderTitle => ("移除音乐文件夹？", "Remove Music Folder?"),
    RemoveFolderDescOne => ("将从索引和播放列表移除该文件夹下的 1 首曲目：{path}", "This will remove 1 track under this folder from the index and playlists: {path}"),
    RemoveFolderDescMany => ("将从索引和播放列表移除该文件夹下的 {count} 首曲目：{path}", "This will remove {count} tracks under this folder from the index and playlists: {path}"),
    EditTrackTitle => ("编辑曲目与标签", "Edit Track & Tags"),
    FileName => ("文件名", "File Name"),
    FileNamePlaceholder => ("文件名（不含扩展名）", "File name (without extension)"),
    TagKeyHeader => ("标签键 Key", "Tag Key"),
    TagValueHeader => ("标签值 Value", "Tag Value"),
    PlaceholderTagKey => ("键，如 Title / Composer / 自定义键", "Key, e.g. Title / Composer / custom"),
    PlaceholderTagValue => ("值（留空则删除该键）", "Value (leave empty to remove the key)"),
    AriaTagKey => ("标签键-{idx}", "Tag key {idx}"),
    AriaTagValue => ("标签值-{idx}", "Tag value {idx}"),
    AriaDeleteTag => ("删除标签-{idx}", "Delete tag {idx}"),
    DeleteRow => ("删除此行", "Delete Row"),
    PlaceholderNewTagKey => ("新增标签键（可输入任意键名）", "New tag key (any name)"),
    AriaNewTagKey => ("新标签键", "New tag key"),
    PlaceholderTagValueShort => ("标签值", "Tag value"),
    AriaNewTagValue => ("新标签值", "New tag value"),
    AddTag => ("添加标签", "Add Tag"),
    ErrInvalidFileName => ("文件名不合法或为空", "Invalid or empty file name"),
    DeleteQuestion => ("删除？", "Delete?"),
    TrashFileDesc => ("「{file_name}」的文件将被移到系统废纸篓（可从废纸篓恢复）。", "The file “{file_name}” will be moved to the Trash (you can restore it from the Trash)."),

    // 智能规则编辑器
    MatchLabel => ("匹配：", "Match:"),
    AriaMatchMode => ("匹配方式", "Match mode"),
    MatchAll => ("全部满足", "Match all"),
    MatchAny => ("任一满足", "Match any"),
    Conditions => ("条件", "Conditions"),
    AriaRangeLow => ("范围下限", "Range minimum"),
    To => ("至", "to"),
    AriaRangeHigh => ("范围上限", "Range maximum"),
    AriaDays => ("天数", "Days"),
    DaysUnit => ("天", "days"),
    PlaceholderText => ("文本", "Text"),
    AriaConditionValue => ("条件值", "Condition value"),
    DeleteCondition => ("删除条件", "Delete Condition"),
    AddCondition => ("添加条件", "Add Condition"),
    SortLabel => ("排序：", "Sort:"),
    AriaSortField => ("排序字段", "Sort by"),
    AriaSortDirection => ("排序方向", "Sort direction"),
    SortAsc => ("升序", "Ascending"),
    SortDesc => ("降序", "Descending"),
    AtMost => ("最多", "Limit to"),
    AriaLimit => ("条数上限", "Track limit"),
    TracksUnit => ("首", "tracks"),

    // 设置窗口
    SettingsTabGeneral => ("通用", "General"),
    SettingsTabAppearance => ("外观", "Appearance"),
    SettingsTabFiles => ("文件与歌单", "Files & Playlists"),
    SettingsTabAbout => ("关于", "About"),
    Settings => ("设置", "Settings"),
    Language => ("界面语言", "Language"),
    LanguageDesc => ("选择界面显示语言", "Choose the language of the interface"),
    Shortcuts => ("快捷键", "Keyboard Shortcuts"),
    ShortcutsDesc => ("空格 播放/暂停 · ⌘, 设置 · F5 重新扫描", "Space Play/Pause · ⌘, Settings · F5 Rescan"),
    ThemeSection => ("主题与配色", "Theme & Colors"),
    AppearanceMode => ("外观模式", "Appearance"),
    AppearanceDesc => ("跟随系统、固定浅色或固定深色，立即生效", "Follow the system, or force light or dark; applied immediately"),
    ThemeAuto => ("跟随系统", "System"),
    ThemeLight => ("浅色", "Light"),
    ThemeDark => ("深色", "Dark"),
    DynamicAccentTitle => ("跟随封面动态取色", "Dynamic Accent from Cover"),
    DynamicAccentDesc => ("开启后整个播放界面背景随封面主色变化，并自动适配浅色/深色", "Tints the whole player background from the cover's dominant color, adapting to light and dark"),
    DynamicAccentAria => ("动态取色", "Dynamic accent"),
    EmbeddedFirstTitle => ("优先使用内嵌封面", "Prefer Embedded Cover"),
    EmbeddedFirstDesc => ("开启后优先显示音频文件内嵌封面（含 Front Cover 与 Media 等图片类型）；关闭后优先用同目录封面图片", "Show cover art embedded in the audio file first (including Front Cover and Media); when off, prefer a cover image in the same folder"),
    EmbeddedFirstAria => ("内嵌封面优先", "Prefer embedded cover"),
    MusicFolders => ("音乐文件夹", "Music Folders"),
    NoFoldersHint => ("尚未添加音乐文件夹，添加后会自动扫描并持续监听新增和删除。", "No music folders yet. Added folders are scanned automatically and watched for changes."),
    IndexedCountOne => ("已索引 1 首 · 自动监听新增/删除", "1 track indexed · watching for changes"),
    IndexedCountMany => ("已索引 {count} 首 · 自动监听新增/删除", "{count} tracks indexed · watching for changes"),
    RemoveFolderButton => ("移除文件夹 {path}", "Remove folder {path}"),
    RescanNow => ("立即重新扫描", "Rescan Now"),
    WatcherNote => ("文件夹监听已内置开启：添加、修改、删除音乐文件会在约 0.3 秒内同步到媒体库。", "Folder watching is always on: added, changed, and deleted audio files sync to the library within about 0.3 seconds."),
    Version => ("版本 {version}", "Version {version}"),
    AboutDesc => ("基于 cpui 构建的本地音乐播放器：支持文件夹动态监听、智能歌单、歌词、封面动态背景与标签编辑。", "A local music player built with cpui: folder watching, smart playlists, lyrics, dynamic cover backgrounds, and tag editing."),

    // macOS 原生菜单
    MenuSettings => ("设置", "Settings"),
    MenuPlayback => ("播放", "Playback"),
    MenuTogglePlay => ("播放/暂停", "Play/Pause"),
    MenuPrevious => ("上一首", "Previous"),
    MenuNext => ("下一首", "Next"),
    MenuToggleMode => ("切换播放模式", "Toggle Play Mode"),
    MenuRescan => ("重新扫描音乐文件夹", "Rescan Music Folders"),
    MenuSearch => ("搜索音乐库…", "Search Music Library…"),

    // 搜索
    SearchPlaceholder => ("搜索歌名、歌手、专辑或文件名…", "Search title, artist, album, or file name…"),
    SearchAria => ("搜索音乐库", "Search music library"),
    SearchResultsCount => ("搜索结果 ({n} 首)", "Search results ({n})"),
    ClearSearch => ("清除搜索", "Clear search"),
    SearchTagLabel => ("搜索：{q}", "Search: {q}"),
    NoSearchMatches => ("没有匹配「{q}」的曲目", "No tracks matching “{q}”"),
    NoSearchMatchesHint => ("试试缩短关键词，或按歌名、歌手、文件名中的片段搜索。", "Try a shorter keyword, or search part of a title, artist, or file name."),

    // 窗口拖动区域
    AriaPlaylistHeader => ("播放列表头部", "Playlist header"),
    AriaNowPlayingHeader => ("当前播放信息", "Now playing"),

    // 端口与后台错误
    ErrFolderAlreadyWatched => ("该文件夹已包含在已监听的 {path} 中", "That folder is already covered by {path}"),
    ErrBuiltinLibraryReadOnly => ("媒体库歌单是内置列表", "The built-in library playlist is read-only"),
    ErrUnsupportedTrash => ("当前端口不支持删除文件", "This port doesn't support deleting files"),
    ErrUnsupportedEdit => ("当前端口不支持编辑文件", "This port doesn't support editing files"),
    ErrUnsupportedReveal => ("当前端口不支持在访达中显示", "This port doesn't support revealing in Finder"),
    ErrTrashFailed => ("移入废纸篓失败：{e}", "Couldn't move to Trash: {e}"),
    ErrRenameFailed => ("重命名失败：{e}", "Rename failed: {e}"),
    ErrUpdateIndex => ("更新索引失败：{e}", "Couldn't update the index: {e}"),
    ErrWatchFolder => ("无法监听文件夹：{path}", "Can't watch folder: {path}"),
    ErrAddContainingFolder => ("请先把所在文件夹加入音乐文件夹：{path}", "Add the containing folder to your music folders first: {path}"),
    ErrBuiltinCannotRemove => ("内置媒体库不能移除", "The built-in library can't be removed"),
    ErrCreatePlaylistNoId => ("创建播放列表未返回 id", "Creating the playlist returned no id"),
    ErrBuiltinCannotDelete => ("内置媒体库不能删除", "The built-in library can't be deleted"),
    ErrFileNotFound => ("文件不存在", "File not found"),
    ErrOpenFinder => ("无法打开访达：{e}", "Can't open Finder: {e}"),
    ErrOpenFinderFailed => ("无法打开访达", "Can't open Finder"),
    ErrOpenFile => ("无法打开文件：{e}", "Can't open file: {e}"),
    ErrUnrecognizedAudio => ("无法识别音频格式：{e}", "Unrecognized audio format: {e}"),
    ErrUnrecognizedFormat => ("无法识别文件格式", "Unrecognized file format"),
    ErrWriteTags => ("写入标签失败：{e}", "Couldn't write tags: {e}"),
    ErrFileNameEmpty => ("文件名不能为空", "File name can't be empty"),
    ErrFileNameInvalid => ("文件名包含非法字符", "File name contains invalid characters"),
    ErrFileNameExists => ("同名文件已存在，未覆盖", "A file with that name already exists; not overwritten"),
    ErrDecode => ("解码失败：{e}", "Decode failed: {e}"),
    ErrNoOutputDevice => ("没有默认音频输出设备", "No default audio output device"),
    ErrReadAudioConfig => ("读取音频配置失败：{e}", "Couldn't read audio configuration: {e}"),
    ErrUnsupportedSampleFormat => ("不支持的音频采样格式：{other}", "Unsupported audio sample format: {other}"),
    ErrOpenStream => ("打开音频流失败：{e}", "Couldn't open audio stream: {e}"),
    ErrOpenOutput => ("无法打开音频输出设备：{e}", "Couldn't open audio output device: {e}"),
}

/// 取指定语言版本的文案（后台线程和菜单刷新用）。
pub fn text(lang: Language, key: Key) -> &'static str {
    let (zh, en) = key.text();
    match lang {
        Language::ZhCn => zh,
        Language::En => en,
    }
}

/// 当前线程语言下的文案。
pub fn tr(key: Key) -> &'static str {
    text(current(), key)
}

/// 把文案中的 `{name}` 占位符替换为参数。
pub fn tr_fmt(key: Key, args: &[(&str, &str)]) -> String {
    let mut s = tr(key).to_string();
    for (name, value) in args {
        s = s.replace(&format!("{{{name}}}"), value);
    }
    s
}

/// 按数量选择单复数文案并替换占位符。
pub fn tr_n(one: Key, many: Key, n: usize, args: &[(&str, &str)]) -> String {
    let key = if n == 1 { one } else { many };
    tr_fmt(key, args)
}

/// 当前语言下的格式化文案（指定语言版本，供菜单等非 UI 路径使用）。
pub fn text_fmt(lang: Language, key: Key, args: &[(&str, &str)]) -> String {
    let mut s = text(lang, key).to_string();
    for (name, value) in args {
        s = s.replace(&format!("{{{name}}}"), value);
    }
    s
}
