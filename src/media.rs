//! 媒体纯函数：LRC 解析、编码解码、封面缩放、主色提取、文件名归一化匹配。

use std::path::{Path, PathBuf};

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use unicode_normalization::UnicodeNormalization;

/// 解析后的歌词文档。
#[derive(Debug, Clone, PartialEq)]
pub enum LyricsDoc {
    /// 带时间轴：每个时间戳对应一个行组（同时间戳多行合并）。
    Timed { lines: Vec<LyricGroup> },
    /// 无时间轴：纯文本，按行保存。
    Plain { lines: Vec<String> },
    /// 无歌词。
    Empty,
}

/// 一个时间点及其文本行组。
#[derive(Debug, Clone, PartialEq)]
pub struct LyricGroup {
    pub time_ms: u64,
    pub texts: Vec<String>,
}

/// 解析 LRC 文本（也兼容内嵌标签里的 LRC）。识别 `[mm:ss]`、`[mm:ss.xx]`、`[mm:ss.xxx]`、一行多标签、
/// 元信息行与 `[offset:]` 偏移；没有任何时间标签时视为纯文本。
pub fn parse_lrc(text: &str) -> LyricsDoc {
    let mut entries: Vec<(u64, String)> = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    let mut offset_ms: i64 = 0;
    let mut has_any_time = false;

    for raw in text.lines() {
        let line = raw.trim_end_matches('\r').trim();
        if line.is_empty() {
            continue;
        }
        let mut times: Vec<u64> = Vec::new();
        let mut rest = line;
        let mut meta = false;
        while rest.starts_with('[') {
            let Some(close) = rest.find(']') else { break };
            let inner = &rest[1..close];
            if let Some(t) = parse_time_tag(inner) {
                times.push(t);
                rest = rest[close + 1..].trim_start();
            } else if let Some(v) = inner.strip_prefix("offset:") {
                if let Ok(n) = v.trim().parse::<i64>() {
                    offset_ms = n;
                }
                meta = true;
                rest = rest[close + 1..].trim_start();
            } else if inner.split(':').next().is_some_and(|k| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphabetic())) {
                meta = true;
                rest = rest[close + 1..].trim_start();
            } else {
                break;
            }
        }
        let content = rest.trim().to_string();
        if !times.is_empty() {
            has_any_time = true;
            for t in times {
                entries.push((t, content.clone()));
            }
        } else if !meta && !content.is_empty() {
            plain.push(content);
        }
    }

    if !has_any_time {
        return if plain.is_empty() { LyricsDoc::Empty } else { LyricsDoc::Plain { lines: plain } };
    }

    // 偏移为正表示歌词提前？LRC 约定：offset 毫秒，正值让歌词提前出现，这里按「时间戳 - offset」处理再夹到 0。
    let mut ordered: Vec<(u64, String)> = entries
        .into_iter()
        .map(|(t, c)| (((t as i64 - offset_ms).max(0)) as u64, c))
        .collect();
    ordered.sort_by_key(|(t, _)| *t);

    let mut lines: Vec<LyricGroup> = Vec::new();
    for (t, c) in ordered {
        if let Some(last) = lines.last_mut() {
            if last.time_ms == t {
                last.texts.push(c);
                continue;
            }
        }
        lines.push(LyricGroup { time_ms: t, texts: vec![c] });
    }
    LyricsDoc::Timed { lines }
}

/// 解析 `mm:ss` / `mm:ss.xx` / `mm:ss.xxx` 形式的时间标签；不是时间标签返回 `None`。
fn parse_time_tag(inner: &str) -> Option<u64> {
    let (mm, rest) = inner.split_once(':')?;
    if mm.is_empty() || !mm.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let (ss, frac) = match rest.split_once('.') {
        Some((s, f)) => (s, Some(f)),
        None => (rest, None),
    };
    if ss.len() != 2 || !ss.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let millis = match frac {
        None => 0,
        Some(f) if f.chars().all(|c| c.is_ascii_digit()) => match f.len() {
            1 => f.parse::<u64>().ok()? * 100,
            2 => f.parse::<u64>().ok()? * 10,
            3 => f.parse::<u64>().ok()?,
            _ => return None,
        },
        Some(_) => return None,
    };
    let minutes: u64 = mm.parse().ok()?;
    let seconds: u64 = ss.parse().ok()?;
    Some((minutes * 60 + seconds) * 1000 + millis)
}

/// 把原始字节解码为文本：BOM → 合法 UTF-8 → chardetng（禁 ISO-2022-JP，提示 zh-CN）。
pub fn decode_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (s, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        return s.into_owned();
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (s, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        return s.into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    let mut det = EncodingDetector::new(Iso2022JpDetection::Deny);
    det.feed(bytes, true);
    let enc = det.guess(Some(b"cn"), Utf8Detection::Allow);
    let (s, _, _) = enc.decode(bytes);
    s.into_owned()
}

/// 读取一个 `.lrc` 文件并解析。
pub fn load_lrc_file(path: &Path) -> std::io::Result<LyricsDoc> {
    let bytes = std::fs::read(path)?;
    Ok(parse_lrc(&decode_text(&bytes)))
}

/// 在 `audio` 同目录找同名 `.lrc`（NFC 归一化 + 忽略大小写）。
pub fn find_lrc_for(audio: &Path) -> Option<PathBuf> {
    let stem = audio.file_stem()?.to_string_lossy().nfc().collect::<String>().to_lowercase();
    let target = format!("{stem}.lrc");
    let entries = std::fs::read_dir(audio.parent()?).ok()?;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().nfc().collect::<String>().to_lowercase();
        if name == target {
            return Some(e.path());
        }
    }
    None
}

/// 在目录中查找本地封面文件：cover/folder/front 的 jpg/png，NFC 忽略大小写。
pub fn find_cover_file(dir: &Path) -> Option<PathBuf> {
    const NAMES: [&str; 6] = ["cover.jpg", "cover.png", "folder.jpg", "folder.png", "front.jpg", "front.png"];
    let entries: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().nfc().collect::<String>().to_lowercase(), e.path()))
        .collect();
    for want in NAMES {
        if let Some((_, p)) = entries.iter().find(|(n, _)| n == want) {
            return Some(p.clone());
        }
    }
    None
}

/// 把封面图片字节解码、裁剪缩放为 512×512 的正方形 RGBA（失败返回 `None`）。
pub fn cover_to_rgba_512(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory(bytes).ok()?;
    let resized = img.resize_to_fill(512, 512, image::imageops::FilterType::Triangle);
    let rgba = resized.to_rgba8();
    Some((rgba.width(), rgba.height(), rgba.into_raw()))
}

/// 把 RGBA 编码为 JPEG 字节。
pub fn encode_jpeg(rgba: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    let rgb = image::RgbImage::from_fn(w, h, |x, y| {
        let i = ((y * w + x) * 4) as usize;
        image::Rgb([rgba[i], rgba[i + 1], rgba[i + 2]])
    });
    let mut out = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut out);
    image::DynamicImage::ImageRgb8(rgb).write_to(&mut cursor, image::ImageFormat::Jpeg).ok()?;
    Some(out)
}

/// 默认强调色（无有效主色时的回退）。
pub const FALLBACK_ACCENT: [u8; 3] = [0x25, 0x63, 0xEB];

/// 主色提取的中间分析结果：桶权重、有效像素比例、主导色 HSV。
struct AccentStats {
    total: usize,
    valid: usize,
    hue: f32,
    sat: f32,
    val: f32,
}

fn accent_stats(rgba: &[u8], w: u32, h: u32) -> Option<AccentStats> {
    const STEP: usize = 8;
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return None;
    }
    let mut weights = [0.0f64; 12];
    let mut sin_acc = [0.0f64; 12];
    let mut cos_acc = [0.0f64; 12];
    let mut sat_acc = [0.0f64; 12];
    let mut val_acc = [0.0f64; 12];
    let mut n_acc = [0.0f64; 12];
    let mut total = 0usize;
    let mut valid = 0usize;
    let mut y = 0usize;
    while y < h {
        let mut x = 0;
        while x < w {
            let i = (y * w + x) * 4;
            let (r, g, b) = (rgba[i] as f32 / 255.0, rgba[i + 1] as f32 / 255.0, rgba[i + 2] as f32 / 255.0);
            total += 1;
            let (hh, s, v) = rgb_to_hsv(r, g, b);
            if s < 0.18 || v < 0.2 || (v > 0.95 && s < 0.25) {
                x += STEP;
                continue;
            }
            valid += 1;
            let bucket = ((hh * 12.0).floor() as usize).min(11);
            let weight = (s * v) as f64;
            weights[bucket] += weight;
            let rad = hh as f64 * std::f64::consts::TAU;
            sin_acc[bucket] += rad.sin() * s as f64 * v as f64;
            cos_acc[bucket] += rad.cos() * s as f64 * v as f64;
            sat_acc[bucket] += s as f64 * weight;
            val_acc[bucket] += v as f64 * weight;
            n_acc[bucket] += 1.0;
            x += STEP;
        }
        y += STEP;
    }
    if total == 0 {
        return None;
    }
    let best = (0..12).fold(0, |a, b| if weights[b] > weights[a] { b } else { a });
    if weights[best] <= 0.0 || n_acc[best] <= 0.0 {
        return None;
    }
    let hue = (sin_acc[best].atan2(cos_acc[best]).rem_euclid(std::f64::consts::TAU) / std::f64::consts::TAU) as f32;
    Some(AccentStats {
        total,
        valid,
        hue,
        sat: (sat_acc[best] / weights[best]) as f32,
        val: (val_acc[best] / weights[best]) as f32,
    })
}

/// 从封面 RGBA 位图提取浅色模式强调色（白底文字可读性，L 夹在 0.36–0.48）。
pub fn extract_accent(rgba: &[u8], w: u32, h: u32) -> Option<[u8; 3]> {
    extract_accent_for(rgba, w, h, false)
}

/// 按深/浅色模式提取强调色：深色背景下提高亮度到 L 0.58–0.70，避免封面色在深底上发暗发浑。
pub fn extract_accent_for(rgba: &[u8], w: u32, h: u32, dark: bool) -> Option<[u8; 3]> {
    let stats = accent_stats(rgba, w, h)?;
    if (stats.valid as f64) < stats.total as f64 * 0.08 {
        return None;
    }
    if stats.sat < 0.35 {
        return None;
    }
    let s = if dark { stats.sat.clamp(0.45, 0.88) } else { stats.sat.max(0.45).min(1.0) };
    let l0 = stats.val * (1.0 - s / 2.0);
    let l = if dark { l0.clamp(0.58, 0.70) } else { l0.clamp(0.36, 0.48) };
    let v = (l * 2.0 / (2.0 - s)).min(1.0);
    let (r, g, b) = hsv_to_rgb(stats.hue, s, v);
    Some([(r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8])
}

/// 动态背景主色：比强调色饱和度略低，交给主题生成器压暗/提亮成整片窗口背景。
pub fn extract_background_color(rgba: &[u8], w: u32, h: u32) -> Option<[u8; 3]> {
    let stats = accent_stats(rgba, w, h)?;
    if (stats.valid as f64) < stats.total as f64 * 0.05 {
        return None;
    }
    let s = stats.sat.clamp(0.35, 0.85);
    let (r, g, b) = hsv_to_rgb(stats.hue, s, stats.val.max(0.45).min(1.0));
    Some([(r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8])
}

/// 检查 sRGB 颜色的相对亮度（0–1），用于测试验证深底对比度。
pub fn relative_luminance(rgb: [u8; 3]) -> f32 {
    let lin = |c: u8| {
        let s = c as f32 / 255.0;
        if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
}

fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d + 6.0) % 6.0 / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h, s, max)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let i = (h * 6.0).floor();
    let f = h * 6.0 - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - f * s);
    let t = v * (1.0 - (1.0 - f) * s);
    match (i as i32).rem_euclid(6) {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}
