# Cpui Music

[![Release](https://img.shields.io/github/v/release/jqtmviyu/cpui_music)](https://github.com/jqtmviyu/cpui_music/releases)

用 [cpui](https://crates.io/crates/cpui) 构建的 macOS 本地音乐播放器：Rust + CPU 渲染的即时模式界面，rodio 播放，lofty 读标签，SQLite 索引本地音乐文件夹。界面参考 foobar2000 的 foobox6 主题，左栏播放列表与智能播放列表，中栏曲目列表，右栏封面与歌词，底部播放控制条。界面文案支持简体中文 / English。

## 功能

- **音乐文件夹监听**：添加音乐文件夹后递归扫描入库，notify 持续监听，新增、修改、重命名、删除文件约一秒内同步到列表；文件缺失时保留条目并置灰。
- **播放**：支持 MP3、FLAC、M4A、OGG、WAV；开始播放时取当前列表顺序为播放队列；顺序播放、单曲循环、随机播放、歌单重复四种模式；MP3 / FLAC 顺序播放无缝衔接。
- **播放列表**：普通播放列表可新建、重命名、删除，从 Finder 拖入音频文件，列表内拖动排序，跨列表拖动；左栏列表可拖动重排；内置「媒体库」列出全部已索引曲目。
- **全库搜索**：点击左栏顶部「+」左边的放大镜，或按 `⌘F` / 菜单「播放 → 搜索音乐库…」在中栏曲目列表顶部居中弹出搜索框；边输入边按空格分词匹配全库歌名、艺术家、专辑与文件名（便于查重避免重复下载）；结果直接在中栏列表展示，支持列头排序与右键菜单，双击以搜索结果为队列播放；点击结果或 `Esc` 会收起输入框但保留搜索结果，方便连续试听该歌手多首歌，左栏底部会出现搜索状态条（点它继续改词、点 `×` 或点左栏歌单退出搜索），不影响正在播放的音乐。
- **智能播放列表**：按 15 个字段（标题、艺术家、专辑、专辑艺术家、流派、年份、时长、比特率、采样率、音轨号、文件夹、最近添加、播放次数、最近播放、跳过次数）与 10 种操作符（等于、包含、不包含、大于、小于、范围、为空、非空、最近 N 天内、早于 N 天前）组合规则，支持全部满足 / 任一满足、排序与条数上限；索引变化后实时重算。
- **封面与动态取色**：优先内嵌封面或同目录 cover / folder / front 图片（可在设置中切换），后台缩放到 512px 缓存；开启动态取色后整窗背景随当前封面主色变化，并适配浅色 / 深色主题。
- **歌词**：读取同目录同名 `.lrc`（自动探测 UTF-8 / UTF-16 / GBK 等编码）或内嵌歌词；带时间轴按行滚动，同一时间戳的多行合并为双语行组，无时间轴纯文本居中显示。
- **标签与文件操作**：右键编辑曲目可修改文件名并增删任意标签键值；在访达中显示；移入废纸篓；下一首播放。
- **曲目表**：显示列可自由开关、拖动调整顺序与宽度，点击表头排序。
- **外观与交互**：跟随系统 / 浅色 / 深色主题，简体中文 / English 界面，macOS 原生菜单（设置、播放控制、重新扫描），设置窗口管理音乐文件夹、语言与外观。
- **会话恢复**：重启后恢复上次选中的列表、播放队列、当前曲目、进度、音量、随机与循环状态，恢复为暂停状态，不自动播放。

## 下载

从 [Releases](https://github.com/jqtmviyu/cpui_music/releases) 下载最新版本：

- **Apple Silicon**：`Cpui Music-<版本>-arm64.dmg`
- **Intel**：`Cpui Music-<版本>-x86_64.dmg`

当前构建使用项目自签名证书（或 ad-hoc 回退）签名，未做苹果公证；同一证书签出的版本更新后 macOS 权限授权可延续。首次打开需在 Finder 中右键应用选择「打开」，或执行：

```sh
xattr -dr com.apple.quarantine "/Applications/Cpui Music.app"
```

## 从源码运行

需要 macOS 与 Rust 1.89 及以上。

```sh
cargo run --release
```

运行测试：

```sh
cargo test
```

音乐库数据位于 `~/Library/Application Support/Cpui Music/`，内含 `library.db` 与 `covers/` 封面缓存。

## 打包

```sh
./packaging/build_app.sh
```

脚本会编译 release 二进制，组装 `dist/Cpui Music.app`（`assets/AppIcon.png` 更新后会自动用 sips 与 iconutil 重建 `assets/AppIcon.icns`），做 ad-hoc 签名并生成 DMG。

## 发布

推送 `v` 开头的标签即触发 GitHub Actions，在 Apple Silicon（`macos-15`）与 Intel（`macos-15-intel`）runner 上分别打包，汇总 DMG 与 `SHA256SUMS` 上传到对应标签的 Release：

```sh
git tag v0.1.0
git push origin v0.1.0
```

版本号取自 `Cargo.toml`，标签需与之保持一致。

## 快捷键

| 快捷键 | 功能 |
|---|---|
| `Space` | 播放 / 暂停 |
| `⌘←` / `⌘→` | 上一首 / 下一首 |
| `⌘,` | 打开设置 |
| `⌘F` | 打开全库搜索框 |
| `Esc`（搜索输入中） | 收起搜索框并保留搜索结果 |
| `⌘N` | 新建播放列表 |
| `⌘⇧N` | 新建智能播放列表 |
| `F5` | 重新扫描音乐文件夹 |

原生「播放」菜单另提供 `⌘P` 播放 / 暂停、`⌘[` 上一首、`⌘]` 下一首、`⌘R` 重新扫描、`⌘F` 搜索音乐库；通知提示统一在窗口顶部居中显示。

## 文档

- [docs/spec.md](docs/spec.md)：实现规格（模块划分、线程与通道、数据库 schema、交互与验收标准）。
- [docs/cpui-best-practices.md](docs/cpui-best-practices.md)：cpui 的列表虚拟化、重绘与性能实践笔记。

## 许可证

本项目采用 [MITNC-1.0（MIT + NO CLAUDE License）](LICENSE) 授权：保留 MIT 的全部权限，但排除 Anthropic, PBC 及其关联方、代理，以及 Claude、Claude Code 等由 Anthropic 运营或控制的模型与工具，授予非排除方的使用、修改与分发权利仅限非排除用途。

这是**源码可用（source-available）**许可，不属于 OSI 定义的开源许可。第三方依赖保留各自许可证，主要包括 cpui（Apache-2.0）与 rodio（MIT 或 Apache-2.0）。
