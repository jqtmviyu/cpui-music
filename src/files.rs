//! 音频文件本机操作：写内置标签（左 key 右 value，含自定义键）、读全部文本键值、重命名与移入废纸篓。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::AudioFile;
use lofty::file::TaggedFileExt;
use lofty::tag::{ItemKey, MergeTag, SplitTag, Tag, TagItem, TagType};

use crate::ports::{TagEdit, TagEntry};

/// 读取文件内置标签的所有文本键值对（用于编辑器预填：常见键转中文/友好名，自定义键保留原名）。
pub fn read_tag_entries(path: &Path) -> Vec<TagEntry> {
    let Ok(tagged) = lofty::probe::Probe::open(path)
        .map_err(|e| e.to_string())
        .and_then(|p| p.options(ParseOptions::new().read_properties(false).read_cover_art(false)).guess_file_type().map_err(|e| e.to_string()))
        .and_then(|p| p.read().map_err(|e| e.to_string()))
    else {
        return Vec::new();
    };
    let mut out: Vec<TagEntry> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for tag in tagged.tags() {
        for item in tag.items() {
            let key = display_key(item);
            if key.is_empty() || seen.contains(&key.to_lowercase()) {
                continue;
            }
            if let Some(val) = item.value().into_string_ref() {
                seen.insert(key.to_lowercase());
                out.push(TagEntry { key, value: val.to_string() });
            }
        }
    }
    // 原生标签里的自定义帧/原子（不在 lofty ItemKey 枚举里的键）也读出来，供用户查看和编辑
    for (k, v) in read_native_text_keys(path) {
        if !seen.contains(&k.to_lowercase()) {
            seen.insert(k.to_lowercase());
            out.push(TagEntry { key: k, value: v });
        }
    }
    out
}

trait ItemValueExt {
    fn into_string_ref(&self) -> Option<&str>;
}

impl ItemValueExt for lofty::tag::ItemValue {
    fn into_string_ref(&self) -> Option<&str> {
        match self {
            lofty::tag::ItemValue::Text(s) | lofty::tag::ItemValue::Locator(s) => Some(s.as_str()),
            _ => None,
        }
    }
}

/// 把 lofty ItemKey 转成用户好认的键名；优先用可逆的标准键名（如 Title/Artist），非标准帧用描述名或 ID。
fn display_key(item: &TagItem) -> String {
    match item.key() {
        ItemKey::TrackTitle => "Title".into(),
        ItemKey::TrackArtist => "Artist".into(),
        ItemKey::AlbumTitle => "Album".into(),
        ItemKey::AlbumArtist => "AlbumArtist".into(),
        ItemKey::Genre => "Genre".into(),
        ItemKey::Year | ItemKey::RecordingDate => "Year".into(),
        ItemKey::TrackNumber => "TrackNumber".into(),
        ItemKey::DiscNumber => "DiscNumber".into(),
        ItemKey::Lyrics | ItemKey::UnsyncLyrics => "Lyrics".into(),
        k => format!("{k:?}"),
    }
}

/// 把用户输入的 key 解析为 lofty ItemKey（支持友好名、Debug 变体名、ID3v2 帧 ID、MP4 ©名）。
fn resolve_item_key(key: &str) -> Option<ItemKey> {
    let k = key.trim();
    if k.is_empty() {
        return None;
    }
    let lower = k.to_ascii_lowercase();
    let fixed = match lower.as_str() {
        "title" => Some(ItemKey::TrackTitle),
        "artist" => Some(ItemKey::TrackArtist),
        "album" => Some(ItemKey::AlbumTitle),
        "albumartist" | "album artist" | "album_artist" => Some(ItemKey::AlbumArtist),
        "genre" => Some(ItemKey::Genre),
        "year" | "date" | "recordingdate" | "recording date" => Some(ItemKey::Year),
        "tracknumber" | "track" | "trackno" | "track_no" => Some(ItemKey::TrackNumber),
        "discnumber" | "disc" => Some(ItemKey::DiscNumber),
        "lyrics" => Some(ItemKey::Lyrics),
        "comment" => Some(ItemKey::Comment),
        _ => None,
    };
    if fixed.is_some() {
        return fixed;
    }
    // ItemKey 的 Debug 名（如 Composer、OriginalArtist）
    for ik in ItemKey::VARIANTS {
        if format!("{ik:?}").eq_ignore_ascii_case(k) {
            return Some(*ik);
        }
    }
    // ID3v2 帧名（TXXX 特殊处理自定义帧；TIT2/TBPM 等标准帧直接映射）
    ItemKey::from_key(TagType::Id3v2, k)
        .or_else(|| ItemKey::from_key(TagType::VorbisComments, &k.to_ascii_uppercase()))
        .or_else(|| ItemKey::from_key(TagType::Mp4Ilst, k))
}

/// 把 `edit.entries` 写进音频文件内置标签：空字符串删除该键，未知键名按自定义文本帧/原子写入。
pub fn write_tags(path: &Path, edit: &TagEdit) -> Result<(), String> {
    if edit.entries.is_empty() && edit.removed_keys.is_empty() {
        return Ok(());
    }
    let ft = lofty::probe::Probe::open(path)
        .map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrOpenFile, &[("e", &e.to_string())]))?
        .guess_file_type()
        .map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrUnrecognizedAudio, &[("e", &e.to_string())]))?
        .file_type()
        .ok_or_else(|| crate::i18n::tr(crate::i18n::Key::ErrUnrecognizedFormat).to_string())?;

    let mut std_edits: Vec<(ItemKey, String)> = Vec::new();
    let mut custom_edits: Vec<(String, String)> = Vec::new();
    let mut seen_custom: HashSet<String> = HashSet::new();

    // 先放被删行的键（value 置空即删除），再放保留/编辑的行：若用户删行后又新增同名键，以新值为准
    let removed = edit.removed_keys.iter().map(|k| crate::ports::TagEntry { key: k.clone(), value: String::new() });
    for entry in removed.chain(edit.entries.iter().cloned()) {
        let entry = &entry;
        let key = entry.key.trim();
        let val = entry.value.trim().to_string();
        if key.is_empty() {
            continue;
        }
        let lower = key.to_ascii_lowercase();
        if let Some(ik) = resolve_item_key(key).filter(|ik| !matches!(ik, ItemKey::Year | ItemKey::RecordingDate) || matches!(lower.as_str(), "year" | "date" | "recordingdate" | "recording date")) {
            // 同 key 多次出现取最后一行，避免重复写
            if let Some(slot) = std_edits.iter_mut().find(|(k, _)| *k == ik) {
                slot.1 = val;
            } else {
                std_edits.push((ik, val));
            }
        } else if seen_custom.insert(lower.clone()) {
            if let Some(slot) = custom_edits.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
                slot.1 = val;
            } else {
                custom_edits.push((key.to_string(), val));
            }
        } else if let Some(slot) = custom_edits.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
            slot.1 = val;
        }
    }

    // 在通用 Tag 上应用标准键修改；年份统一写到 RecordingDate
    let apply_std = |tag: &mut Tag| {
        tag.re_map(ft.primary_tag_type());
        for (ik, val) in &std_edits {
            if *ik == ItemKey::Year {
                tag.remove_key(ItemKey::Year);
                tag.remove_key(ItemKey::RecordingDate);
                if !val.is_empty() {
                    tag.insert_text(ItemKey::RecordingDate, val.clone());
                }
            } else if val.is_empty() {
                tag.remove_key(*ik);
            } else {
                tag.remove_key(*ik);
                tag.insert_text(*ik, val.clone());
            }
        }
    };

    match ft {
        lofty::file::FileType::Mpeg => {
            use lofty::mpeg::MpegFile;
            let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path).map_err(|e| e.to_string())?;
            let mut audio = MpegFile::read_from(&mut f, ParseOptions::new()).map_err(|e| e.to_string())?;
            let native = audio.id3v2().cloned().unwrap_or_else(|| lofty::id3::v2::Id3v2Tag::default());
            let (rem, mut tag) = native.split_tag();
            apply_std(&mut tag);
            let mut merged: lofty::id3::v2::Id3v2Tag = rem.merge_tag(tag);
            apply_id3_custom(&mut merged, &custom_edits);
            audio.set_id3v2(merged);
            std::io::Seek::rewind(&mut f).map_err(|e| e.to_string())?;
            audio.save_to(&mut f, WriteOptions::default()).map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrWriteTags, &[("e", &e.to_string())]))?;
        }
        lofty::file::FileType::Flac => {
            use lofty::flac::FlacFile;
            let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path).map_err(|e| e.to_string())?;
            let mut audio = FlacFile::read_from(&mut f, ParseOptions::new()).map_err(|e| e.to_string())?;
            let vc = audio.vorbis_comments().cloned().unwrap_or_default();
            let (rem, mut tag) = vc.split_tag();
            apply_std(&mut tag);
            let mut merged = rem.merge_tag(tag);
            apply_vorbis_custom(&mut merged, &custom_edits);
            audio.set_vorbis_comments(merged);
            std::io::Seek::rewind(&mut f).map_err(|e| e.to_string())?;
            audio.save_to(&mut f, WriteOptions::default()).map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrWriteTags, &[("e", &e.to_string())]))?;
        }
        lofty::file::FileType::Mp4 => {
            use lofty::mp4::Mp4File;
            let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path).map_err(|e| e.to_string())?;
            let mut audio = Mp4File::read_from(&mut f, ParseOptions::new()).map_err(|e| e.to_string())?;
            let ilst = audio.ilst().cloned().unwrap_or_default();
            let (rem, mut tag) = ilst.split_tag();
            apply_std(&mut tag);
            let mut merged = rem.merge_tag(tag);
            apply_mp4_custom(&mut merged, &custom_edits);
            audio.set_ilst(merged);
            std::io::Seek::rewind(&mut f).map_err(|e| e.to_string())?;
            audio.save_to(&mut f, WriteOptions::default()).map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrWriteTags, &[("e", &e.to_string())]))?;
        }
        lofty::file::FileType::Vorbis => {
            use lofty::ogg::VorbisFile;
            let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path).map_err(|e| e.to_string())?;
            let mut audio = VorbisFile::read_from(&mut f, ParseOptions::new()).map_err(|e| e.to_string())?;
            let vc = audio.vorbis_comments().clone();
            let (rem, mut tag) = vc.split_tag();
            apply_std(&mut tag);
            let mut merged = rem.merge_tag(tag);
            apply_vorbis_custom(&mut merged, &custom_edits);
            audio.set_vorbis_comments(merged);
            std::io::Seek::rewind(&mut f).map_err(|e| e.to_string())?;
            audio.save_to(&mut f, WriteOptions::default()).map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrWriteTags, &[("e", &e.to_string())]))?;
        }
        lofty::file::FileType::Ape | lofty::file::FileType::WavPack => {
            use lofty::ape::ApeFile;
            let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path).map_err(|e| e.to_string())?;
            let mut audio = ApeFile::read_from(&mut f, ParseOptions::new()).map_err(|e| e.to_string())?;
            let ape = audio.ape().cloned().unwrap_or_default();
            let (rem, mut tag) = ape.split_tag();
            apply_std(&mut tag);
            let mut merged = rem.merge_tag(tag);
            for (k, v) in &custom_edits {
                let ak = k.to_ascii_uppercase();
                merged.remove(&ak);
                if !v.is_empty() {
                    if let Ok(item) = lofty::ape::ApeItem::new(ak.clone(), lofty::tag::ItemValue::Text(v.clone())) {
                        merged.insert(item);
                    }
                }
            }
            let _ = TagType::Ape;
            audio.set_ape(merged);
            std::io::Seek::rewind(&mut f).map_err(|e| e.to_string())?;
            audio.save_to(&mut f, WriteOptions::default()).map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrWriteTags, &[("e", &e.to_string())]))?;
        }
        _ => {
            // 其它格式回退到通用 TaggedFile 写入标准键
            let mut tagged = lofty::probe::Probe::open(path)
                .map_err(|e| e.to_string())?
                .options(ParseOptions::new().read_properties(false).read_cover_art(true))
                .guess_file_type()
                .map_err(|e| e.to_string())?
                .read()
                .map_err(|e| e.to_string())?;
            let mut tag = tagged.primary_tag().or_else(|| tagged.first_tag()).cloned().unwrap_or_else(|| Tag::new(ft.primary_tag_type()));
            apply_std(&mut tag);
            tagged.insert_tag(tag);
            let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path).map_err(|e| e.to_string())?;
            std::io::Seek::rewind(&mut f).map_err(|e| e.to_string())?;
            tagged.save_to(&mut f, WriteOptions::default()).map_err(|e| crate::i18n::tr_fmt(crate::i18n::Key::ErrWriteTags, &[("e", &e.to_string())]))?;
        }
    }
    Ok(())
}

fn apply_id3_custom(id3: &mut lofty::id3::v2::Id3v2Tag, edits: &[(String, String)]) {
    use lofty::id3::v2::{ExtendedTextFrame, Frame, FrameId, TextInformationFrame};
    for (k, v) in edits {
        if k.eq_ignore_ascii_case("TXXX") {
            continue;
        }
        if let Ok(fid) = FrameId::new(k.to_string()) {
            // 4 位合法帧 ID（Txxx 扩展帧除外的标准/自定义文本帧）
            if let FrameId::Valid(_) = fid {
                if v.is_empty() {
                    id3.remove(&fid).for_each(drop);
                } else {
                    let tx = TextInformationFrame::new(fid.clone(), lofty::TextEncoding::UTF8, v.clone());
                    id3.remove(&fid).for_each(drop);
                    id3.insert(Frame::Text(tx));
                }
                continue;
            }
        }
        id3.remove_user_text(k);
        if !v.is_empty() {
            id3.insert(Frame::UserText(ExtendedTextFrame::new(lofty::TextEncoding::UTF8, k.clone(), v.clone())));
        }
    }
}

fn apply_vorbis_custom(vc: &mut lofty::ogg::tag::VorbisComments, edits: &[(String, String)]) {
    for (k, v) in edits {
        let uk = k.to_ascii_uppercase();
        vc.remove(&uk).for_each(drop);
        if !v.is_empty() {
            vc.insert(uk, v.clone());
        }
    }
}

fn apply_mp4_custom(ilst: &mut lofty::mp4::Ilst, edits: &[(String, String)]) {
    use lofty::mp4::{Atom, AtomData, AtomIdent};
    for (k, v) in edits {
        let ident = if let Some(rest) = k.strip_prefix("----:") {
            if let Some((mean, name)) = rest.split_once(':') {
                AtomIdent::Freeform { mean: mean.to_string().into(), name: name.to_string().into() }
            } else {
                AtomIdent::Freeform { mean: "com.apple.iTunes".into(), name: rest.to_string().into() }
            }
        } else if let Some(rest) = k.strip_prefix('©') {
            let tail = rest.as_bytes();
            if tail.len() == 3 {
                AtomIdent::Fourcc([0xA9, tail[0], tail[1], tail[2]])
            } else {
                AtomIdent::Freeform { mean: "com.apple.iTunes".into(), name: k.clone().into() }
            }
        } else if k.len() == 4 && k.is_ascii() {
            let mut bytes = [0u8; 4];
            bytes.copy_from_slice(k.as_bytes());
            AtomIdent::Fourcc(bytes)
        } else {
            AtomIdent::Freeform { mean: "com.apple.iTunes".into(), name: k.clone().into() }
        };
        let _ = ilst.remove(&ident);
        if !v.is_empty() {
            ilst.insert(Atom::new(ident, AtomData::UTF8(v.clone())));
        }
    }
}

fn read_native_text_keys(path: &Path) -> Vec<(String, String)> {
    let Ok(ft) = lofty::probe::Probe::open(path)
        .map_err(|e| e.to_string())
        .and_then(|p| p.options(ParseOptions::new().read_properties(false).read_cover_art(false)).guess_file_type().map_err(|e| e.to_string()))
        .and_then(|p| p.read().map_err(|e| e.to_string()))
        .map(|t| t.file_type())
    else {
        return Vec::new();
    };
    let ft = ft;
    match ft {
        lofty::file::FileType::Mpeg => {
            use lofty::id3::v2::{Frame, FrameId};
            let Ok(f) = std::fs::File::open(path) else { return Vec::new() };
            let Ok(audio) = lofty::mpeg::MpegFile::read_from(&mut std::io::BufReader::new(f), ParseOptions::new()) else { return Vec::new() };
            let mut out = Vec::new();
            if let Some(id3) = audio.id3v2() {
                for fr in id3.iter() {
                    match fr {
                        Frame::UserText(et) => out.push((et.description.to_string(), et.content.to_string())),
                        Frame::Text(ti) => {
                            let id = ti.id().as_str();
                            // 已能被 ItemKey 表示的帧不重复列
                            if ItemKey::from_key(TagType::Id3v2, id).is_none() {
                                out.push((id.to_string(), ti.value.to_string()));
                            }
                        }
                        _ => {}
                    }
                }
            }
            let _ = FrameId::new("TIT2");
            out
        }
        lofty::file::FileType::Flac => {
            let Ok(f) = std::fs::File::open(path) else { return Vec::new() };
            let Ok(audio) = lofty::flac::FlacFile::read_from(&mut std::io::BufReader::new(f), ParseOptions::new()) else { return Vec::new() };
            let mut out = Vec::new();
            if let Some(vc) = audio.vorbis_comments() {
                for (k, v) in vc.items() {
                    if ItemKey::from_key(TagType::VorbisComments, k).is_none() {
                        out.push((k.to_string(), v.to_string()));
                    }
                }
            }
            out
        }
        lofty::file::FileType::Mp4 => {
            use lofty::mp4::AtomData;
            let Ok(f) = std::fs::File::open(path) else { return Vec::new() };
            let Ok(audio) = lofty::mp4::Mp4File::read_from(&mut std::io::BufReader::new(f), ParseOptions::new()) else { return Vec::new() };
            let mut out = Vec::new();
            if let Some(ilst) = audio.ilst() {
                for atom in ilst.into_iter() {
                    use lofty::mp4::AtomIdent;
                    let is_std = match atom.ident() {
                        AtomIdent::Fourcc(b) => {
                            // lofty 的 MP4 键表用 \xa9xxx 转义形式表示 © 原子
                            let key_str = fourcc_escape_key(b);
                            ItemKey::from_key(TagType::Mp4Ilst, &key_str).is_some()
                        }
                        _ => false,
                    };
                    if is_std {
                        continue;
                    }
                    // 自定义键在界面上显示简洁名字（iTunes 自由原子去掉 ----:mean: 前缀）
                    let ident = match atom.ident() {
                        AtomIdent::Fourcc(b) => String::from_utf8_lossy(b).to_string(),
                        AtomIdent::Freeform { mean, name } if mean == "com.apple.iTunes" => name.to_string(),
                        AtomIdent::Freeform { .. } => atom.ident().to_string(),
                    };
                    for d in atom.data() {
                        if let AtomData::UTF8(s) = d {
                            out.push((ident.clone(), s.clone()));
                        }
                    }
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

/// 重命名文件名主体（保留扩展名）：拒绝空名、路径分隔符与 `.`/`..`；目标已存在则报错不覆盖。
pub fn renamed_path(src: &Path, new_stem: &str) -> Result<PathBuf, String> {
    let stem = new_stem.trim();
    if stem.is_empty() {
        return Err(crate::i18n::tr(crate::i18n::Key::ErrFileNameEmpty).into());
    }
    if stem.contains('/') || stem.contains('\\') || stem.contains('\0') || stem == "." || stem == ".." {
        return Err(crate::i18n::tr(crate::i18n::Key::ErrFileNameInvalid).into());
    }
    let parent = src.parent().unwrap_or_else(|| Path::new(""));
    let ext = src.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
    let target = if ext.is_empty() { parent.join(stem) } else { parent.join(format!("{stem}.{ext}")) };
    if target != src && target.exists() {
        return Err(crate::i18n::tr(crate::i18n::Key::ErrFileNameExists).into());
    }
    Ok(target)
}

/// 把 MP4 四字节码转为 lofty 键表使用的转义字符串（如 `[0xA9,b'n',b'a',b'm']` -> `\xa9nam`）。
fn fourcc_escape_key(b: &[u8; 4]) -> String {
    let mut out = String::new();
    for &byte in b {
        if (0x20..0x7F).contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("\\x{byte:02x}"));
        }
    }
    out
}
