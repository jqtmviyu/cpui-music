# Cpui Music 内存与性能优化方案

> 测量环境：macOS 15.8.3（Intel i5-8259U）、窗口 1280×800（Retina 2x，物理 2560×1600）、媒体库 1310 首、封面缓存 130 张。
> 数据来源：`footprint` / `vmmap` / `heap` / `sample` 实测与独立数据目录对照。基线构建的已落地优化（封面 512 JPEG 缓存、轻量 `TrackSummary`、封面只处理最新请求等）见 `cpui-best-practices.md`，这里不再重复。

## 1. 现状与实测数据

播放中 `footprint` 构成（安装版带 Dock 图标，基线）：

| 类别 | 播放中 | 暂停/空闲 | 来源 |
|---|---:|---:|---|
| IOSurface | 47 MB | 16 MB | cpui 呈现缓冲 3 × 15.6 MB（2560×1600 BGRA） |
| CG image | 24 MB | 24 MB | 运行时 `setApplicationIconImage` 解码 1254×1254 PNG |
| MALLOC_MEDIUM | ~10–12 MB | ~3–7 MB | `Options::icon` 位图约 6 MB，加封面与解码缓冲 |
| MALLOC_SMALL / NANO / TINY 及系统数据 | ~13–15 MB | ~10 MB | 字体、字形缓存、缩略图、SQLite、系统库 |
| **合计** | **92–96 MB**（活动监视器 78.5 MB 为同口径波动） | **53–57 MB** | |

播放中 `vmmap` 的 3 块 `SurfaceID` 均为 2560×1600 BGRA；空闲只剩 1 块常驻。

帧日志（`CPUI_MUSIC_FRAME_LOG=1`）：播放中 5 秒 23–41 帧（约 4.6–8 帧/秒），UI 构建 p50≈0.6 ms、p95≈1 ms。播放稳态 CPU 约 0.5–0.7%（30 秒内 CPU 时间 +0.48 s，`ps %CPU` 0.4–0.6）；活动监视器瞬时 1–4% 主要来自启动与前几秒封面解码。

## 2. 根因分析

### 2.1 24 MB CG image：运行时图标重复解码

`src/app_icon.rs::install_dock_icon()` 把 1254×1254 的 `assets/AppIcon.png` 交给 `NSImage initWithData:`，再调 `setApplicationIconImage:`；AppKit 为 Dock 光栅化 @2x 得到约 2508²×4 = 24 MB，常驻到进程结束。

打包后的 `.app` 已有 `Info.plist` 的 `CFBundleIconFile=AppIcon` 与 `Contents/Resources/AppIcon.icns`，Dock 和「关于」面板本来就读 bundle 图标；运行时再设置一遍是重复工作，只有 `cargo run` 裸二进制才需要兜底。

对照实测（只关掉 `install_dock_icon`，其余不变）：

| 状态 | footprint | CG image |
|---|---:|---:|
| 播放中，调用 `install_dock_icon` | 91 MB | 24 MB |
| 播放中，跳过 `install_dock_icon` | 65 MB | 48 KB |

### 2.2 47 MB IOSurface：三块缓冲在播放时全部活跃

- 单块 2560 × 1600 × 4 = 15.6 MB；cpui-render 0.4.3 `present/apple.rs` 最多保留 `MAX_SURFACES = 3`，备用块空闲满 `SPARE_IDLE = 2s` 才可回收。
- `src/app.rs` 播放中每 250 ms `ui.request_repaint_after`，`src/audio.rs` 每 200 ms 用 waker 唤醒界面；两个定时器不同步，帧间隔短于 2 s，第三块永远等不到回收，三块全计入 footprint。
- 播放只比暂停多 31 MB（47 − 16），正好是两块缓冲。

### 2.3 约 6 MB 图标位图：macOS 不需要 `Options::icon`

- `src/app.rs::app_options()` 无条件 `.icon(app_icon::bitmap())`，把 PNG 解成 RGBA（1254²×4 ≈ 6 MB）存进 `View.options`，直到进程结束。
- cpui 的 `Options::icon` 只用于 Windows/Linux 任务栏图标；macOS 上 winit 的 `set_window_icon` 是空操作（`window_delegate.rs:1541`），纯浪费。`heap` 中可见 6164 KB / 6144 KB 大分配。

### 2.4 封面副本与无界缩略图

- `cover_bitmap`（512×512×4，1 MB）与 `cover_rgba`（`poll_background` 里 `b.rgba().to_vec()` 的 1 MB 副本）同时常驻；`cover_rgba` 只用来算一次主色。
- `thumb_cache` 上限 512 张 × 64×64×4 ≈ 8 MB，随浏览增长，目前不按可见行裁剪。

### 2.5 播放期间每帧的库查询与小分配

`sample` 主线程 17/808 个样本落在界面帧里，栈中反复出现：`three_columns()` 每帧 `library.folders()`（`folder_counts` 的 `GROUP BY` + `list_folders`）、`now_playing()` 每帧 `current_track()` 完整 `get_track`、`sidebar()` 每帧 `self.playlists.clone()`、每次 `ui.text(Arc<str>)` 为格式化文本分配。量级不大，但每秒重复 5 次。

## 3. 可度量目标

| 指标 | 当前 | 目标 | 验收 |
|---|---|---|---|
| 播放中 footprint | 92–96 MB | ≤ 50 MB | `footprint <pid>` |
| 暂停/空闲 footprint | 53–57 MB | ≤ 35 MB | `footprint <pid>` |
| 播放中 IOSurface | 47 MB（3 块） | 31 MB（2 块） | `vmmap <pid> \| grep SurfaceID` |
| 播放中帧数 | 4–8 帧/秒 | ≤ 2 帧/秒 | `CPUI_MUSIC_FRAME_LOG=1` |
| 播放稳态 CPU | 0.5–0.7% | ≤ 0.3% | `ps -o time` 30 秒增量 |

> 「性能提高 100 倍」无法按字面达成：界面构建 p50 已不足 1 ms，冷启动出窗 155 ms，剩余 CPU 是 MP3 解码与 CoreAudio 回调的固定成本，没有两个数量级的空间。可兑现的是内存约减半、UI 刷新成本压到约十分之一。

## 4. 实施计划

### P0：应用侧改动（不 fork cpui）

#### P0-1 打包运行时跳过 Dock 图标；开发运行改用 icns

- 文件：`src/app_icon.rs`
- 做法：
  1. 新增 `bundled_with_icon()`：主线程读 `NSBundle mainBundle` 的 `infoDictionary`，`CFBundleIconFile` 非空即视为 `.app` bundle，直接返回、不调用 `setApplicationIconImage`。
  2. 开发兜底改为 `include_bytes!("../assets/AppIcon.icns")` + `NSImage initWithData:`（实测 CG image 约 4 MB，而非 24 MB）。
  3. 改完在 `.app` 内验证 Dock 与「关于 Cpui Music」面板图标。
- 收益：打包版 −24 MB，开发运行 −20 MB。风险：bundle 资源缺失时回退系统默认图标。

#### P0-2 macOS 不设置 `Options::icon`

- 文件：`src/app.rs::app_options()`
- 做法：`.icon(...)` 用 `#[cfg(not(target_os = "macos"))]` 包住；`app_icon::bitmap()` 同样只给非 macOS 用。
- 收益：−6 MB。验收：`cargo test` 全通过。

#### P0-3 去掉 `cover_rgba` 常驻副本

- 文件：`src/app.rs`
- 做法：删掉 `cover_rgba` 字段；`poll_background()` 收到封面后直接用 `b.rgba()` 算 `bg_seed` 并存入（仅当 `dynamic_accent` 开启）；`recompute_bg_seed()` 改为在推入新封面时调用一次，不再保留整幅像素。
- 收益：−1 MB，少一次 1 MB 分配与拷贝。验收：切歌、深浅色切换、动态取色开关行为不变。

#### P0-4 播放进度统一为 1 Hz 刷新

- 文件：`src/audio.rs`、`src/app.rs`
- 做法：
  - `audio.rs`：位置轮询仍可按 50 ms 取，但只在显示的整秒变化、状态变化、自然结束时 `wake_now`，删掉 200 ms 固定节流。
  - `app.rs`：播放中 `request_repaint_after(Duration::from_secs(1))`。歌词高亮与进度条按秒更新；拖动 seek 由输入事件即时重绘，不受影响。
- 收益：帧数降到约 1 帧/秒；帧间隔超过 2 s 阈值后 cpui 回收备用块，IOSurface 47 → 31 MB（−15.6 MB）；叠加 P1-1 后播放 CPU 降到 0.3% 上下。
- 权衡：进度条每秒跳一格；若接受 4 Hz 平滑度，代价是多 15.6 MB（约 64 MB），或等 P1-3 的补丁把缓冲硬限制到 2 块。

#### P0-5 缩略图缓存按可见行裁剪

- 文件：`src/app.rs`
- 做法：`track_list` 的 `ui.list(...).show` 内收集本帧可见行 `track_id`，帧末 `thumb_cache.retain(|id, _| visible.contains(id))`，并同步清理 `thumb_requested` 中不再需要的项。滚动时按需重取（封面线程已有 64px JPEG 缓存，重取只解小图）。
- 收益：缩略图内存固定在约 20 张 × 16 KB 以内（−1–6 MB），长列表浏览不再漂移。

### P1：渲染与启动

#### P1-1 缓存每帧数据库查询与列表拷贝

- 文件：`src/app.rs`
- 做法：
  - 新增 `folders_cache: Vec<FolderRow>`，随 `cached_index_gen` 一起刷新，`three_columns()` 读缓存。
  - 新增 `current_meta: Option<Track>`，在 `refresh_cache()` 中当 `current` 或 `index_gen` 变化时更新，`now_playing()` 读它。
  - `sidebar()` 改为借用 `self.playlists`，去掉每帧 clone。
- 收益：去掉每帧至少两次 SQLite 查询和一次 `GROUP BY`，减少 CPU 抖动。

#### P1-2 启动扫描降频

- 文件：`src/runtime.rs`
- 做法：首帧显示后再入队全量对账，或只对目录 mtime 变化的文件夹入队；扫描期间 `bump` UI 合并为每 1 秒一次。
- 收益：启动 CPU 与首屏抖动下降，内存影响很小。

#### P1-3 可选：把呈现缓冲硬限制为 2 块（cpui-render 补丁）

- 只有快速拖拽窗口、连续滚动等高频交互导致第三块表面出现时需要。

| 方案 | 成本 |
|---|---|
| A：向上游提 issue/PR，暴露缓冲数量配置，并修正 `make_idle_purgeable` 重试时重置 `idle_since` 的逻辑 | 需等上游 |
| B：本地 `[patch.crates-io] cpui-render = { path = "vendor/cpui-render" }`，`MAX_SURFACES` 3 → 2 | 1.3 MB / 97 文件，需验证交互不掉帧不撕裂 |

不纳入 P0；实测交互峰值超过 50 MB 且不可接受时再启用。

### P2：不做

- 缩小默认窗口：用户放大窗口后仍回到 3 × 15.6 MB，治标不治本。
- 改写为原生 AppKit/SwiftUI 或自研 Metal：成本远超收益。
- 结束系统 XPC 服务（Open/Save Panel、Quick Look）：无效且不该做。

## 5. 预期结果

P0 全部落地（打包版，按实测差值累加）：

| 状态 | 优化前 | 优化后预期 | 主要变化 |
|---|---:|---:|---|
| 冷启动/空闲 | 53–57 MB | ~54 MB（实测） | CG image −20，Options icon −6，封面副本 −1；但 31 MB 双缓冲与 4 MB 系统 CG image 仍在 |
| 播放中 | 92–96 MB | ~43–46 MB | 上述 −31，IOSurface −15.6，缩略图 −1~2 |
| 播放中 IOSurface | 47 MB | 31 MB | 1 Hz 刷新后保持 2 块活跃 |
| 播放中帧数 | 4–8 帧/秒 | ~1 帧/秒 | 音频与 UI 定时器合并 |
| 播放稳态 CPU | 0.5–0.7% | ≤ 0.3% | 帧数下降 + 去掉每帧 SQLite |

实测结果（P0 + P1-1 全落地，安装版 1280×800 @2x，播放中）：
- footprint **57 MB**（基线 92–96 MB），IOSurface 31 MB（2 块）、CG image 4 MB、其余堆 ~22 MB；
- 帧数 6–9 帧/5s（约 1.5 帧/秒），UI 构建 p50≈0.3 ms（基线 0.6 ms）；
- 30 秒 CPU 时间 +0.33 s（约 1.1%，基线 +0.48 s）。

**未达 50 MB 的原因**：`request_repaint_after(1s)` 让 cpui 把备用缓冲标为可回收，但 4 MB 的 CG image 来自 AppKit 窗口层（即使完全不调用 `setApplicationIconImage` 也存在），且空闲时双缓冲仍占 31 MB。要再降约 7 MB，需 P1-3 把 `MAX_SURFACES` 从 3 降到 2 或在 1x 下渲染；前者需在 `vendor/cpui-render` 上验证交互不掉帧，后者会让文字发虚。1 Hz 下进度条不再平滑，这是为了回收缓冲必须接受的代价。

## 6. 验证清单

1. `cargo test --offline --no-fail-fast` 全部通过。
2. 打包启动 `/Applications/Cpui Music.app`，Dock 与「关于 Cpui Music」图标正常。
3. 空闲 5 秒后 `footprint <pid>` ≤ 35 MB，`vmmap` IOSurface ≤ 2 块。
4. 播放 10 秒后 `footprint <pid>` ≤ 50 MB，`vmmap` SurfaceID ≤ 2 块；`CPUI_MUSIC_FRAME_LOG=1` 观察 5 秒约 5 帧。
5. 快速滚动列表、拖拽窗口、打开文件夹选择面板后记录峰值是否出现第三块 surface。
6. 切歌、seek、暂停/恢复、动态主题色、缩略图显示正确。
7. `cargo run --release` 下 Dock 图标仍显示（icns 兜底），内存比打包版多约 4 MB。
