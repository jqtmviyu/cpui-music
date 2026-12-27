use cpui_music::media::*;

#[test]
fn lrc_multiple_tags_and_offset_and_meta() {
    let text = "[ti:Song]\n[ar:Artist]\n[offset:500]\n[00:01.00][00:03.50]Hello\n[00:02.20]World\n";
    let doc = parse_lrc(text);
    let LyricsDoc::Timed { lines } = doc else { panic!("expected timed") };
    // offset 500 让时间提前：1.00->0.50, 2.20->1.70, 3.50->3.00
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].time_ms, 500);
    assert_eq!(lines[0].texts, vec!["Hello"]);
    assert_eq!(lines[1].time_ms, 1700);
    assert_eq!(lines[1].texts, vec!["World"]);
    assert_eq!(lines[2].time_ms, 3000);
}

#[test]
fn lrc_same_timestamp_merges_into_bilingual_group() {
    let text = "[00:05.09]アリ！？ナシ！？\n[00:05.09]有把？没把？\n[00:08.15]次\n";
    let LyricsDoc::Timed { lines } = parse_lrc(text) else { panic!() };
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].texts, vec!["アリ！？ナシ！？", "有把？没把？"]);
}

#[test]
fn lrc_plain_text_has_no_timeline() {
    let doc = parse_lrc("第一行\n第二行\n");
    assert_eq!(doc, LyricsDoc::Plain { lines: vec!["第一行".into(), "第二行".into()] });
    assert_eq!(parse_lrc("   \n"), LyricsDoc::Empty);
}

#[test]
fn decode_gbk_bytes() {
    // "你好" in GBK: C4 E3 BA C3
    let bytes = [0xC4u8, 0xE3, 0xBA, 0xC3];
    assert_eq!(decode_text(&bytes), "你好");
}

#[test]
fn cover_scales_to_512_square() {
    // 100x40 red image encoded as PNG
    let img = image::RgbImage::from_pixel(100, 40, image::Rgb([255, 0, 0]));
    let mut buf = Vec::new();
    image::DynamicImage::ImageRgb8(img).write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png).unwrap();
    let (w, h, rgba) = cover_to_rgba_512(&buf).unwrap();
    assert_eq!((w, h), (512, 512));
    assert_eq!(rgba[0], 255);
    assert_eq!(rgba[1], 0);
}

#[test]
fn accent_from_pure_red_image() {
    let w = 64u32;
    let h = 64u32;
    let rgba: Vec<u8> = (0..w * h).flat_map(|_| [220u8, 30, 30, 255]).collect();
    let got = extract_accent(&rgba, w, h).unwrap();
    // 红色 hue 主导
    assert!(got[0] > 120 && got[0] > got[1] * 2, "got {got:?}");
}

#[test]
fn accent_gray_falls_back() {
    let w = 32u32;
    let h = 32u32;
    let rgba: Vec<u8> = (0..w * h).flat_map(|_| [128u8, 128, 128, 255]).collect();
    assert!(extract_accent(&rgba, w, h).is_none());
    assert_eq!(FALLBACK_ACCENT, [0x25, 0x63, 0xEB]);
}

#[test]
fn decode_utf16le_and_be_with_bom_and_nfc_cover_lookup() {
    let text = "[00:01.00]中文歌词";
    let mut le = vec![0xFF, 0xFE];
    for u in text.encode_utf16() {
        le.extend_from_slice(&u.to_le_bytes());
    }
    assert_eq!(cpui_music::media::decode_text(&le), text);
    let mut be = vec![0xFE, 0xFF];
    for u in text.encode_utf16() {
        be.extend_from_slice(&u.to_be_bytes());
    }
    assert_eq!(cpui_music::media::decode_text(&be), text);

    // NFC 归一化匹配：文件名用 NFD 分解形式（如 macOS HFS+/APFS 常见）也应找到同名 lrc
    use unicode_normalization::UnicodeNormalization;
    let dir = tempfile::tempdir().unwrap();
    let nfd_stem: String = "café".nfd().collect();
    let audio = dir.path().join(format!("{nfd_stem}.mp3"));
    std::fs::write(dir.path().join(format!("{nfd_stem}.lrc")), text.as_bytes()).unwrap();
    let found = cpui_music::media::find_lrc_for(&audio).expect("nfd lrc matched by nfc");
    assert_eq!(found.extension().and_then(|e| e.to_str()), Some("lrc"));
}

#[test]
fn dynamic_accent_adapts_lightness_for_dark_vs_light_backgrounds() {
    // 一张暗红色封面：浅色模式 L 在 0.36–0.48，深色模式亮度显著提升（L 0.58–0.70）
    let rgba: Vec<u8> = (0..32 * 32).flat_map(|_| [150u8, 24, 24, 255]).collect();
    let light_acc = extract_accent_for(&rgba, 32, 32, false).unwrap();
    let dark_acc = extract_accent_for(&rgba, 32, 32, true).unwrap();
    let l_light = relative_luminance(light_acc);
    let l_dark = relative_luminance(dark_acc);
    assert!(l_dark > l_light, "dark-mode accent should be brighter than light-mode accent: light={l_light} dark={l_dark} rgb={dark_acc:?}");
    // 白底对比度 >= 4.5（L <= 0.183 时白对比度 >= 4.56）
    assert!(l_light <= 0.19, "light accent contrast on white ok: {l_light}");
    // 黑底对比度 >= 3.0（L >= 0.1）
    assert!(l_dark >= 0.1, "dark accent contrast on dark surface ok: {l_dark}");
}
