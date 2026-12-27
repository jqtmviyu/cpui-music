# cpui 最佳实践（基于 Winc 调研与 Cpui Music 实测）

> 参考来源：[DEEIX-AI/Winc](https://github.com/DEEIX-AI/Winc)（`c2724d2`）、cpui 0.4.3 / cpui-render 0.4.3 / cpui-test 0.4.3 源码，以及本项目多轮真实性能采样。

## 0. 先看清 Winc 的底层模型

Winc 并不是 `impl cpui::App` 的范例——它的 `Cargo.toml` 只依赖 **`cpui-render`**（纯 CPU 文字整形、光栅化、绘制 API）与 **`cpui-icons`**，窗口与事件循环直接用 `winit`：

- 自己维护一个 `App` 状态结构体 + `dirty` 脏标记 + `Layout`/`hits` 命中表 + `winit::EventLoopProxy<UserEvent>` 消息泵。
- 绘制是手写的 `fn draw(app: &mut App, frame: &mut Frame)`，能控制到每个矩形是否重画、保存图层快照（`Capture`）等细节。

我们的 `Cpui Music` 使用的是 **`cpui`（立即模式 `App` trait：`App::update` + `App::ui`）**。Winc 的**因果原则与架构方法大部分可以平移**，但自绘层的 API（如 `frame.capture`、`hits`）不能照搬，下面每条都标明适用边界。

---

## 1. 状态与组件组织

**Winc 的做法**
- `App` 是唯一中心状态体，字段按注释分组（`model` / 面板子状态 / 输入 / 布局与命中 / `frame` 渲染状态）。
- 逻辑按功能拆子模块：`impl App { ... }` 放在 `app/<feature>.rs`，只读写 `App` 字段，不各自持有长期 UI 状态。
- 绘制按面板拆纯函数 `draw_xxx(app, frame)`，顶层一个总控函数决定绘制顺序；布局几何集中在独立的 `Layout` 中计算。
- 后台任务回传统一走**消息枚举**（Winc 的 `UserEvent`），后台线程只发「某件事完成了」，结果数据放共享队列，主线程在 `finished` / `poll_*` 中统一收取合并。

**Cpui Music 怎么落地（cpui `App` 模型）**
- `App` 结构体持有全部业务与界面状态（播放会话 `PlaySession`、当前曲目 `TrackId`、缓存的 `TrackSummary` 列表、列配置 `UiSettings`、三个端口）。
- 业务状态放 `MusicApp` 字段；**`ui.local` 只用于纯视图局部小状态**（下拉展开、局部拖拽起点），不要存播放队列或当前曲目 id。
- 把状态更新/后台消费放在 `App::update(&mut self, app: &mut AppControl)`（或 `tick()`）里，把三栏渲染拆成独立方法/文件 `sidebar` / `track_list` / `now_playing` / `transport`；`App::ui` 保持声明式组装。
- 后台线程（索引线程、封面线程、音频引擎）**只通过通道传数据 + `Waker` 通知「有结果可取」**，绝不直接改 UI 状态。

---

## 2. 列表与虚拟化

**Winc 的做法**
- 只遍历可视区间：`first = (scroll / ROW).floor()`，`visible = (h / ROW).ceil() + 1`；固定行高（如 24px/32px）不逐行动态测量。
- 行内跨帧小缓存以**业务稳定键**（如 `TrackId`）而不是行号做 key，并且每帧结束 `retain` 掉不在本帧可见集合里的条目，防止长列表内存无界增长。
- 选中态存 `TrackId`，不存 `selected_row: usize`（增删/重排/过滤后行号会错位）。

**Cpui Music 现状与改进点**
- 已经使用 `ui.list(count).row_height(32).row_key(|i| rows[i].track.id).show(...)`——cpui 内部只构建视口内 `first..last` 的行，`row_key` 保证插入/排序时行状态不串。
- **注意保留 `row_key`**：若去掉 `row_key`，排序或插入后 cpui 按索引复用控件状态会错位。
- 数据层只缓存轻量行（`TrackSummary`：需要的列字段 + 预格式化 `Arc<str>`/`String`），不要把 24 列全字段 `Track` 塞进 `cached_tracks`。
- 待办改进：把 `selected_row: Option<usize>` 改为 `selected_track_id: Option<i64>`，避免在列表中间插入「下一首播放」后选中行跳变。

---

## 3. CPU 占用与重绘（最关键）

**Winc 的做法**
- **隐藏/遮挡即不画**：窗口最小化或不可见时不渲染、停掉 DisplayLink（对应 cpui 的 `AppControl::is_window_minimized` / `Waker`）。
- **静态界面画完即停**：没有动画时下一帧唤醒时间 `next_frame = None`；只有真有过渡动画才按显示器刷新间隔排帧。
- **绝不在后台事件里直接高频催画**：macOS 上 `request_redraw` 会立即重画而不等刷新率，连发 `wake()` 会让绘制频率远超 60Hz。
- 后台持续产出（如全局搜索）按固定间隔（`GLOBAL_POLL = 100ms`）收取合并结果，而不是每来一条结果就重绘一次；输入用 150–300ms 防抖。

**Cpui Music 的实测教训（已落地）**
- **cpui 的 `Waker::wake()` 行为**：查看 `cpui/src/app/runner.rs` 可见，收到 `Event::Wake` 时执行的是 `self.update(...)` **加 `self.redraw_all()` 立即全窗口重绘**！
- 所以**音频引擎线程绝不能 50ms 一次 `waker.wake()`**（否则每秒 20 次以上全窗 CPU 光栅化），正确做法是：
  - 离散事件（切歌、自然播完、解码失败、封面解码完成）→ 立即 `waker.wake()`。
  - 播放进度位置 → 引擎线程最多 **每 200ms 唤醒一次 UI**，UI 侧播放中用 `ui.request_repaint_after(Duration::from_millis(250))`（4Hz）自己刷新进度文字和歌词高亮；暂停/停止后不再排 `request_repaint_after`。
- **不要用 `try_seek` 在挂起的声卡流上阻塞**：rodio 的 `Player::try_seek` 会阻塞等 CoreAudio 回调线程处理。若把声卡流 `pause()` 挂起后再调 `try_seek`，引擎线程会永久死锁（歌曲播不出，UI 却以为在播放而持续重绘）。**必须先启动流（`stream.play()` + `player.play()`）再 `try_seek`**；暂停态手动 seek 时先临时开流 seek 完再挂回。
- **音频引擎非播放态阻塞在 `rx.recv()`**（不 `recv_timeout(50ms)`），暂停/停止/自然播完调用 `stream.pause()` 挂起声卡，CoreAudio IO 线程零唤醒。
- 单元格文本预计算：把 `title_text`、`artist_text`、`bitrate_text`、`duration_text` 在入库/缓存刷新时生成一次（`Arc<str>`），可见行渲染时零分配借用；只有当前播放行的剩余时间按**秒数变化**时才重新 `format!`。

---

## 4. 构建配置（直接决定 dev 模式体验）

**Winc 的 `Cargo.toml` 配置与因果链**
- `debug` 构建默认**所有依赖（包括 CPU 渲染器 `cpui`/`cpui-render`）都是 `opt-level = 0` 无优化**。文字整形、圆角裁切、逐像素填充在没有优化时极慢，单帧 CPU 绘制就要几毫秒，一旦播放进度触发重绘，CPU 立刻到 30–50%。
- 解决：**dev 下只让自己的 crate 保持 `opt-level = 0`（编译快、方便调试），所有依赖开 `opt-level = 2` 且关掉调试信息**；同时 `[profile.dev] debug = "line-tables-only"`（保留 panic 文件与行号，显著加快编译）。

`Cpui Music` 已采用：

```toml
[profile.dev]
debug = "line-tables-only"

[profile.dev.package."*"]
opt-level = 2
debug = false

[profile.release]
opt-level = 3
lto = "thin"
codegen-units = 1
```

> 注意 Winc 的一个提醒：release 不要全局用 `opt-level = "s"` 配 fat LTO（会把逐像素光栅化循环优化小而非快），并单独给渲染 crate 设 `opt-level = 2`/`3`。`lto = "thin"` 在不显著拖慢构建的前提下拿到跨 crate 内联收益。

---

## 5. 内存管理：先分清「谁占的内存」再对症下药

**Winc 的做法**
- macOS 自定义全局分配器 `LargeAlloc`：**≥ 1 MiB 且对齐 ≤ 4 KiB 的块直接 `mmap` 向内核申请、释放时立即 `munmap`**，小块走系统 `System` 分配器。
- 原因：macOS 系统分配器会把释放的大块留在 `MALLOC_LARGE` 空闲缓存里，RSS/footprint 虚高（反复分配释放 2.7MB 块 60 次后残留 56MB），且 `MallocLargeCache=0` 在新系统不生效。
- 只把入口函数标 `#[inline(never)]`，避免每个分配点内联导致二进制膨胀数百 KB。

**Cpui Music 实测结论（不要盲目照抄）**
- 用 macOS 自带 `footprint` 分析 `Cpui Music` 播放时 ~70MB 内存构成：
  - **`IOSurface`（窗口显示后备缓冲）占约 47MB**，由 WindowServer/系统图形层分配，**不是 Rust 堆内存**。
  - `MALLOC_SMALL` + `MALLOC_MEDIUM`（Rust 字符串、`Vec`、封面像素缓冲）合计约 15–20MB。
- 因此 `LargeAlloc` **管不到那 47MB 的 IOSurface**，对它没有作用，还会给 ≥1MB 块分配带来每次清零页的延迟。真正有效且已落地的内存优化是：
  - 封面在**后台线程缩到 512×512 并编码为 JPEG 缓存**后才转 `Bitmap`（UI 不持有原图 1000–2000px RGBA）；
  - 列表只保留轻量 `TrackSummary`，行数据不存重复大结构；
  - 切换曲目时 `RealCovers` 只处理最新请求（丢弃积压的旧封面请求）；
  - 将来若出现多 MB 级的 PCM 缓冲池或大图缓存反复分配释放，再考虑按 `LargeAlloc` 模式加 `mmap` 分配器。

---

## 6. 动画、圆角、阴影与主题

- **圆角半径与字号取整**：用模块级常量（如 `ROW_HEIGHT = 32.0`），字号差值用固定值（如当前歌词行 `font_size + 1.0`），避免 12.92px 这类非整数像素笔画发虚。
- **CPU 渲染避免大面积每帧特效**：不给封面加全幅模糊阴影/实时毛玻璃；封面圆角直接靠容器 `.rounded(t.radius_lg).overflow_hidden()` 裁剪已缩好的位图。
- **主题直切不做过渡**：动态取色时用 `Theme::light().with_accent(...)` 并设 `motion: 0.0`（也符合 foobox6 干脆换色的观感，且避免 `set_theme` 触发额外 pass 干扰弹窗/菜单状态）。
- **主题集中派生**：强调色变化时生成一次 `Theme` 并缓存 `applied_accent` 比较，相同颜色不重复 `set_theme`。

---

## 7. 诊断工具与测试方法

**性能诊断（借鉴 Winc 的 `frame_log.rs` 与 `bench`）**
- 用 `CPUI_TRACE=1 cargo run --release` 看窗口帧日志（`frame drawn=true damaged=... repaint=...`），确认空闲时没有 `repaint=true`。
- 用 macOS `top -l 4 -s 1 -pid <pid>` 与 `/usr/bin/sample <pid> 3` 采样线程栈，确认 CPU 花在哪条线程、哪个函数（比只看活动监视器百分比可靠得多）。
- 建议（后续可加）：环境变量 `CPUI_MUSIC_FRAME_LOG=1` 开启时统计每帧耗时，每 5 秒输出 p50/p95/max，默认零开销。

**测试方法（与本项目 TDD 接缝结合）**
- **业务行为断言优先，不锁颜色 RGB 细节**：断言点哪个按钮/右键菜单后发什么命令、数据库里有什么、界面出现什么文本（Winc `CONTRIBUTING.md` 同样明确「Tests check behavior, not appearance」）。
- **端口替身与无窗口测试**：
  - UI 测试用 `cpui-test::Harness` + 内存端口替身（`FakeAudio`/`FakeLibrary`/`FakeCovers`），不需要真实声卡与文件系统；
  - 替身与真实实现保持同一套行为契约（例如 `FakeLibrary` 也置顶内置媒体库、`AudioPort` 发 `Play` 后快照变 `Playing`）；
  - **后台引擎真实链路必须有集成测试**：`tests/audio.rs` 增加真实 `engine_loop` 播放测试（不依赖离线 `Player::new()`），正是这条测试抓出了 `stream.pause()` 下 `try_seek` 死锁和 `Player::clear()` 竞态两个真实 bug。
- 性能基准作为独立压测运行（硬链接 1300 首真实曲目测 `add_folder` 返回时间、首曲出现时间与总扫描时间），设合理阈值，不依赖脆弱的固定 sleep。
