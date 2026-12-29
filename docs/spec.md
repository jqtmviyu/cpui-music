# Cpui Music 实现规格

> 来源：`.scratch/cpui_music/map.md` 与 12 张决策票、`research/` 下 4 份调研。术语见 `GLOSSARY.md`。
> 目标：在 macOS 15（Intel x86_64）上可日常听歌的单窗口本地音乐播放器；第一版以 `cargo run --release` 运行。

## 1. 依赖（`Cargo.toml`）

```toml
[package]
name = "cpui_music"
version = "0.1.0"
edition = "2024"
rust-version = "1.89"

[dependencies]
cpui = { version = "0.4.3", features = ["jpeg"] }
rodio = { version = "0.23.0", default-features = false, features = ["playback", "mp3", "flac", "mp4", "vorbis", "wav"] }
lofty = "0.26.0"
rusqlite = { version = "0.44.0", features = ["bundled"] }
notify = "9.0.1"
image = { version = "0.25.10", default-features = false, features = ["jpeg", "png"] }
encoding_rs = "0.8.44"
chardetng = "1.0.0"
unicode-normalization = "0.1.26"
serde = { version = "1.0.230", features = ["derive"] }
serde_json = "1.0.157"
rand = "0.10.5"
directories = "6.0.0"
```

- 安装：Rust 1.100.1 已装在 `~/.cargo/bin`（`~/.zshrc` 已加 PATH）；cargo 走 USTC 镜像（`~/.cargo/config.toml`）。
- 不加 `cpui-desktop`（托盘/全局快捷键/单实例出界）；不加 `cpui` 的 `webp`、`i18n`、`word-break` features。应用界面文案中文直接写在代码里，不需要 `i18n`。
- 数据目录：`directories::ProjectDirs::from_path(PathBuf::from("Cpui Music")).data_dir()` → macOS `~/Library/Application Support/Cpui Music/`，内含 `library.db`、`covers/`。

## 2. 模块划分

```
src/
  main.rs          创建 Options、启动 3 个后台线程、cpui::run
  app.rs           App 实现：持有全部界面状态，App::ui 三栏布局，App::update 消费后台通道
  audio/
    engine.rs      EngineCommand / EngineEvent / EngineSnapshot 定义
    thread.rs      音频引擎线程：rodio MixerDeviceSink + Player + EmptyCallback
  library/
    db.rs          SQLite 连接、schema 初始化、查询与写入函数
    scan.rs        lofty 解析、目录对账、全量扫描
    watch.rs       notify 监听 + 事件去抖 + 目录对账触发
    index.rs       索引线程主循环：命令通道、写库、bump index_gen、wake
  media/
    cover.rs       封面提取、解码、512x512 缩放、缓存文件、Bitmap 生成（封面线程）
    lyrics.rs      .lrc 查找与编码探测、LRC 解析、内嵌歌词读取
    accent.rs      从封面 Bitmap 提取主色
  playlist/
    model.rs       Playlist / PlaylistKind / 普通列表操作
    smart.rs       Rule / Condition / 字段与操作符定义、JSON 序列化、SQL 编译
  session.rs       播放会话、随机与循环前进逻辑、音量、持久化
  ui/
    sidebar.rs     左栏
    track_list.rs  中栏表头与虚拟列表
    now_playing.rs 右栏封面、信息、歌词
    transport.rs   底部传输条
    dialogs.rs     新建/重命名列表、编辑智能规则、设置、确认框
    theme.rs       浅色主题、动态 accent、颜色计算
```

每个后台线程通过 `mpsc::channel` 收命令、`Arc<Mutex<Snapshot>>` 或事件通道回传状态、`Waker::wake()` 唤醒 UI；UI 在 `App::update` 里统一消费（见各票）。

## 3. 线程与通道

| 线程 | 输入 | 输出 | 唤醒 |
|---|---|---|---|
| 音频引擎 `audio::thread` | `Receiver<EngineCommand>` | `Arc<Mutex<EngineSnapshot>>`（含 `ended`/`failed` 队列） | `EmptyCallback` 与状态变化时 `waker.wake()` |
| 索引线程 `library::index` | `Receiver<IndexCommand>`（`AddFolder`/`RemoveFolder`/`PlayRecorded`/`SkipRecorded`/`Rescan`） | `Arc<AtomicU64> index_gen`、只读 `Connection` 给 UI 查询 | 每次写库后 `fetch_add` + `waker.wake()` |
| 封面线程 `media::cover` | `Receiver<CoverRequest>` | `Sender<(CoverResult)>` + UI 内存缓存 | 回传后 `waker.wake()` |
| UI 线程 | — | 渲染、发命令、读快照 | `request_repaint_after(250ms)` 仅播放中 |

- `App::update`：读 `index_gen`（变化则刷新左栏计数与当前列表）、读引擎快照（`ended`/`failed` → 走前进逻辑；状态变化 → 更新界面）、排空封面结果（更新 `Bitmap`、算主色、`set_theme`）、处理设置对话框的 `file_dialog_result`。
- `App::close_requested`：写 `session` 与 `ui` 设置后返回 `true`。
- 启动顺序：打开 DB → 启动音频引擎（失败则记录 `fatal`）→ 启动索引线程（注册监听 + 启动扫描）→ 启动封面线程 → `cpui::run`。

## 4. 数据表 schema

与票「索引数据库与监听管线」一致：`folders`、`tracks`、`playlists`、`playlist_items`、`smart_rules`、`settings`、`meta`。约束与索引照抄该票。`PRAGMA journal_mode=WAL; synchronous=NORMAL; foreign_keys=ON;`。

- UI 线程用只读 `Connection`（`open_with_flags(SQLITE_OPEN_READ_ONLY)`）查询；写操作全部发给索引线程。
- `meta.schema_version = "1"`；首次打开时 `execute_batch` 建表。

## 5. 音频引擎

- 启动时 `DeviceSinkBuilder::open_default_sink()` 成功则 `Player::connect_new(sink.mixer())`；失败写入 `snapshot.fatal`，UI 禁用播放按钮并 toast。
- 解码统一 `DecoderBuilder::new().with_data(File::open(path)?).with_byte_len(len).with_hint(ext).with_seekable(true).with_gapless(true).build()`。
- `Play { generation, current, next, start }`：`player.pause()` → `player.clear()` → append 解码器 + `EmptyCallback` → 若 `next` 有值再 append 解码器 + `EmptyCallback` → `player.play()` → `start > 0` 时 `try_seek(start.clamp(0, duration))`。
- 每首的 `EmptyCallback` 发送 `EngineEvent::Ended { track_id, generation }` 并 `waker.wake()`。
- `Enqueue { generation, next }`：追加下一首（队列保持 current + next）。
- `Pause` / `Resume` / `Stop` / `Seek(pos)` / `SetVolume(gain)`。
- 主循环：`recv_timeout(50ms)` 收命令 → `try_iter` 收事件 → 取 `player.get_pos()`（仅 Playing/Paused 且 current 存在时）写入快照 `position` → 状态有变化才更新与 `wake()`。
- UI：播放中用 `ui.request_repaint_after(Duration::from_millis(250))`；进度条拖动时本地值优先，松开发 `Seek(duration * fraction)`。
- 音量：`gain = (v / 100.0).powi(2)`；静音发 `SetVolume(0.0)`。

## 6. 索引与监听

- **扫描**：对每个已注册文件夹递归（跳过隐藏项、扩展名过滤）→ 与 DB 对账（解析 `lofty`、`read_cover_art(false)`；`size+mtime_ns` 未变跳过）→ 缺失置 `missing=1` → 每 50 个文件或 200ms 提交并 bump `index_gen`。
- **监听**：`notify::recommended_watcher` 递归监听每个文件夹；事件路径送索引线程；500ms 静默合并（最长 2s）；对涉及目录做 `read_dir` 对账（幂等）。
- **增删文件夹**：
  - 添加：查重（相同路径或父/子嵌套）→ 插 `folders` → 全量扫描该目录 → `watch`。
  - 移除：确认框显示将移除曲目数 → 删 `folders`（级联删 `tracks`、`playlist_items`）→ `unwatch`。
  - 首次启动 `folders` 为空 → 全窗空状态引导「添加音乐文件夹…」。
- **曲目 `missing`**：监听对账发现文件不在 → `missing=1`（行保留）；文件重新出现 → `missing=0` 并重解析。
- UI 刷新：`index_gen` 变化 → 重新查询当前列表（普通列表 join `playlist_items`；智能列表重新编译执行规则）、更新左栏计数、若当前曲目元数据变了更新右栏与封面请求。

## 7. 封面、歌词、主色

- **封面线程**：`CoverRequest { track_id, path, dir, mtime_ns }`；缓存 `covers/<track_id>-<mtime_ns>.jpg` 已存在则直接读；否则内嵌 `tag.pictures()`（优先 `CoverFront`，否则第一张）→ 无则目录枚举匹配（NFC 归一化 + 忽略大小写：`cover.jpg`, `cover.png`, `folder.jpg`, `folder.png`, `front.jpg`, `front.png`）→ `image::load_from_memory` → `resize_to_fill(512, 512, FilterType::Triangle)` → 写 JPEG（85）→ 返回 `(track_id, Bitmap::from_jpeg(bytes))`。任何失败返回每曲目的「无封面」结果。
- 清理：同一 `track_id` 的旧 `covers/<track_id>-*.jpg` 在新缓存写完时删除（可选，启动时清理一次）。
- **歌词**：`lyrics.rs` 提供 `load(path, dir, embedded_lyrics_text) -> LyricsDoc`：
  1. 枚举 `dir` 匹配 `<stem>.lrc`（NFC + 忽略大小写）；
  2. 读字节 → BOM 检测（UTF-8 / UTF-16LE / UTF-16BE）→ 合法 UTF-8 → `chardetng::EncodingDetector`（`Iso2022JpDetection::Deny`，hint `zh-CN`）→ `encoding_rs` 解码；
  3. 解析：`[mm:ss.xx]`、`[mm:ss.xxx]`、`[mm:ss]`、一行多标签展开、元信息行 `[ti:] [ar:] [al:] [by:] [offset:] [ver:] [length:]`、`[offset:]` 整体平移；同时间戳多行合并为一个**行组**；无时间戳 → `Plain` 模式；
  4. 无 `.lrc` 则取内嵌 `ItemKey::Lyrics` 再 `ItemKey::UnsyncLyrics`（第一个非空）按同样 LRC 规则解析，失败则纯文本。
- **主色**：对当前封面 `Bitmap`（已缩到 ≤512）采样（步长约 8px）：过滤 `s < 0.18`、`v < 0.2`、`v > 0.95 && s < 0.25` 的像素；按色相 30° 分 12 桶，权重 = 像素数 × 平均饱和度 × 平均亮度；取最高桶加权平均 HSV → 亮度压到 `[0.36, 0.48]`、饱和度 ≥ 0.45 → HSL/RGB。有效像素 < 8% 或饱和度 < 0.35 → 回退 `#2563EB`。结果与上次不同时 `ui.set_theme(Theme::light().with_accent(color))`。

## 8. 界面结构

- `Options::new("Cpui Music").size(1280, 800).min_size(980, 620).appearance(Appearance::Light).theme(light_theme()).keymap(keymap)`；`FontSet::cjk_language = Some("zh-CN")`，`.font(FontSpec::Name("PingFang SC".into()))`。
- 根布局：`column().fill()` → 上行 `row().fill()`（三栏）→ 底部传输条（高 64）。
- 三栏：`ui.resizable(&mut left_w)`（左 220，160–360，`min_rest(640)`）→ `ui.resizable(&mut right_w).size_second()`（右 340，260–480，`min_rest(400)`）→ 中栏 `.fill()`。
- 左栏：标题行（`sidebar_label("播放列表")` + `Plus` + 滑杆 `Settings` 建智能列表）→ 列表（`ui.list` 或 `ui.reorderable` 风格的 `drag_source`/`drop_target` 排序）→ 底部 `Settings` 齿轮行。每行：名称 `.truncate()`、右侧曲目数；选中 `t.background.mix(t.accent, 0.12)`；普通列表行可拖拽排序；单击切换、双击从第一首播放、右键菜单（播放/重命名/删除）。
- 搜索入口为悬浮层，不改变原有三栏表头与列表位置：左栏顶部「播放列表」标题行的 `+` 左边放一个放大镜按钮，点击它或按 `⌘F` / 原生菜单「播放 → 搜索音乐库…」在中栏表头下方居中弹出宽 440px 搜索浮层并自动聚焦。输入词 trim 后非空即对全库搜索（标题、艺术家、专辑、文件名，空格分词 AND，`missing = 0`），中栏列表实时展示结果并保留列头排序；`playlist_id` 不变，搜索时左栏歌单取消高亮。点击浮层外部（包括中栏曲目行，方便连续播放该作者多首）或按 Esc 只收起输入浮层、保留搜索词与结果；浮层收起时左栏底部显示搜索状态条（点关键词重开输入框，点 `×` 清空退出），点击左栏任意歌单同样退出搜索恢复原列表，均不中断播放或清空播放队列；搜索态下拖入文件不默认落到原普通列表。搜索结果双击或右键播放时以当前搜索结果为队列快照（`origin_playlist` 记为内置媒体库）。
- 中栏：表头（状态 28、标题 Grow 1.6、艺术家 Grow 1.0、比特率 56 右对齐、时长 56 右对齐 tabular）高 28；`ui.list(n).row_height(32).row_key(|i| rows[i]).fill()` 自绘行；背景优先级：当前播放 `t.accent.alpha(0.10)` > 选中 `mix(0.14)` > 悬停 `t.muted`；缺失行文字 `t.muted_foreground` 且标题后加「（缺失）」；状态列当前播 `Play` 图标、缺失 `Alert`；时长当前播放显示 `-mm:ss`；单击选中、双击播放、右键菜单（播放/下一首播放/从播放列表移除；智能列表无移除）；切歌时 `scroll_to_row` 一次。
- 右栏：`ui.scroll().fill()` 内：封面方形容器（`aspect_ratio(1.0).overflow_hidden().rounded(t.radius_lg)`，无封面居中 `MusicNote`）→ 标题 `heading` 居中 `.line_clamp(2)` → `艺术家 · 专辑` → `separator()` → 歌词区（当前行组 `t.accent`、字号 14 加粗，左侧 2px accent 竖条，`scroll_into_view`；双语行组其余行 `text_sm().muted()`；纯文本居中；无歌词「暂无歌词」）。
- 底部传输条（高 64，上边框 `t.border`）：`Shuffle`（激活 accent）、`SkipBack`、`Play`/`Pause` 圆形 accent 大按钮、`SkipForward`、`Stop`、当前时间、进度 `slider`、总时长、`Repeat`（关闭/All/One + 角标 `1`）、音量 `VolumeHigh`/`VolumeOff` + 滑块（宽 100）。
- 对话框：
  - `dialog("playlist-name")`：新建/重命名播放列表（`text_input` + 保存/取消；新建智能播放列表时改为打开 `edit-smart`）。
  - `dialog("edit-smart")`：智能播放列表编辑器（名称、`segmented` ALL/ANY、条件行 `select` 字段 + `select` 操作符 + 值控件 + `Trash`、`+ 添加条件`、排序字段 `select` + 升/降 `segmented`、条数上限 `number_input`、保存/取消；校验错误用 `ui.field().error()`）。
  - `dialog("settings")`：音乐文件夹列表（路径 + 曲目数 + 移除）+「添加文件夹…」→ `FileDialog::open_folder()`。
  - `alert_dialog`：删除列表确认、移除文件夹确认。
- Toast：拖入成功、无法播放、文件被移除、索引错误。

## 9. 交互与状态

- 播放会话（票「播放会话与状态持久化」）：`queue` 快照、`play_order`、`cursor`、`repeat`、`shuffle`、`volume`、`muted`、`position_ms`、`playlist_id`、`was_playing`；启动恢复为 Paused（不自动播放），过滤已删除的 track_id。
- `advance(reason)`：自然结束（`Ended` 当前曲）→ 若预载 next 已开始，则 current = next 并对再下一首 `Enqueue`；手动 Next/Prev/双击 → 发 `Play`（带预载 next）；到边界按 `repeat` 处理（Off 停止、All 回到 0 并随机重洗、One 只对自然结束重播当前曲）。
- 失败曲目：`failed` 或 `Ended` 后计算 next 时若缺失/失败 → 跳过并 toast，最多尝试 `queue.len()` 次。
- 播放统计：首个 `Playing` 快照记录 `play_count+1`、`last_played_at=now`；手动切走/停止时若已播 `< 50%` 且 `≥ 3s` 记 `skip_count+1`（自然结束不计）。
- 拖入：`ui.files_hovering()` 且指针在左栏/中栏时高亮目标；`ui.dropped_files()` 过滤音频扩展名、目录递归；未在索引中的路径若位于已监听文件夹则解析入库，否则 toast 拒绝；追加到目标普通列表末尾。列表内 `drag_source` + `drop_target` 重排。
- 快捷键（`actions!` + `Keymap::bind`）：`Space` 播放/暂停、`mod-right` 下一首、`mod-left` 上一首、`mod-,` 打开设置、`mod-n` 新建播放列表、`mod-shift-n` 新建智能播放列表、`F5` 重新扫描、`mod-f` 聚焦搜索框（原生「播放」菜单亦提供 `⌘F`）。输入框聚焦时框架会忽略动作（`action.rs:393` 注明「Keys are ignored while a focused widget handles them」）。菜单项 `.action(..)` + `.shortcut(..)`。

## 10. 关键流程

1. **首次启动**：建库 → `folders` 空 → 空状态引导 → 用户选文件夹 → `AddFolder` → 扫描进度（`done/total`，每个目录先计数）→ 渐进出现左栏/列表。
2. **播放**：双击行 → 取当前列表顺序为 `queue` → 按模式生成 `play_order`、`cursor` → `Play{current, next}` → 快照变 Playing → 记统计 → 4Hz 刷新进度、歌词高亮 → 自然结束回调 → 记 current=next、`Enqueue` 再下一首。
3. **智能播放列表重算**：`index_gen` 变化或打开该列表 → `compile_sql(rules)` 执行 → 匹配 `Vec<TrackId>` 变化则替换显示与左栏计数。
4. **拖入文件**：`dropped_files` → 解析/入库 → 写 `playlist_items` → bump `index_gen` → toast。

## 11. 验收标准

- `cargo run --release` 在 macOS 15 打开窗口，标题「Cpui Music」，浅色主题。
- 添加 `~/Music` 下任意文件夹：扫描完成（1310 文件全库约 1s 级）、中栏出现曲目；新增/删除/改名文件在 ≤ 1s 内反映到列表（改名后旧条目变灰缺失、新条目出现）。
- 播放 mp3/flac/m4a/ogg/wav：进度 4Hz 更新；暂停/恢复/seek（拖动松手后位置正确）；上一首/下一首/停止；随机/三种循环语义正确；顺序播放 MP3/FLAC 无间隙（m4a 允许 ~50ms 静音）。
- 封面显示 512 缩略图且切换曲目不卡顿（后台缩放）；无封面占位；主色随封面变化（无有效主色回退 `#2563EB`）。
- 歌词：旁路 GBK `.lrc` 正确显示中文；内嵌多行 LRC 双语时间轴滚动；纯文本居中；无歌词占位。
- 普通播放列表：新建、重命名、删除、拖入音频文件、拖动排序、右键移除、曲目数；智能播放列表：新建/编辑/全部满足与任一满足/各操作符/排序/上限；索引变更后自动重算；缺失曲目不出现。
- 重启后恢复：左栏选中列表、队列、当前曲目、位置（Paused）、音量、静音、随机/循环。
- 删除正在播放的文件：当前曲播完后自动下一首；不崩溃。
- 空闲（暂停/停止）时窗口不再重绘（`CPUI_TRACE=1` 验证无持续输出）。
- `cargo test`：smart.rs 规则编译 SQL 单测（各字段/操作符/AND-OR/排序/上限）、lyrics.rs 解析与编码单测、accent.rs 取色单测、session 前进逻辑单测。

## 12. 已知限制

- AAC/m4a 无 gapless（symphonia 未处理 iTunSMPB），切换有 20–50ms 静音。
- ogg seek 误差 ±23ms。
- 不支持 SYLT 同步歌词。
- 第一版只有浅色主题；不做媒体库视图、频谱、评分、桌面集成、打包分发、在线歌词/封面、标签写回、CUE/APE/WV/DSD。
