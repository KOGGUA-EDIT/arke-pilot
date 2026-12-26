//! Type-aware extended file metadata shown in the Properties modal.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use arke_core::{Entry, EntryKind};
use arke_core::filetype::{FileKind, file_kind};
use arke_core::format::format_size;

/// A titled group of `(label, value)` metadata rows for the Properties modal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PropertySection {
    /// Section heading (e.g. `"容器信息"`, `"视频轨道"`, `"图像信息"`).
    pub(crate) title: String,
    /// Ordered key-value pairs inside this section.
    pub(crate) rows: Vec<(String, String)>,
}

impl PropertySection {
    fn new(title: impl Into<String>, rows: Vec<(String, String)>) -> Option<Self> {
        let rows: Vec<(String, String)> = rows
            .into_iter()
            .filter(|(_, v)| !v.trim().is_empty())
            .collect();
        (!rows.is_empty()).then(|| Self {
            title: title.into(),
            rows,
        })
    }
}

/// Inspects `path` and returns type-specific extended metadata sections.
pub(crate) fn query_extended_properties(path: &Path) -> Vec<PropertySection> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Vec::new();
    };
    if meta.is_dir() {
        return Vec::new();
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let entry = Entry::new(
        name.as_str(),
        EntryKind::File,
        meta.len(),
        meta.modified().ok(),
        0,
    );
    let kind = file_kind(&entry);

    let sections = match kind {
        FileKind::Video => probe_video(path),
        FileKind::Audio => probe_audio(path),
        FileKind::Image => probe_image(path, &ext),
        FileKind::Pdf => probe_pdf(path),
        FileKind::Document | FileKind::Spreadsheet | FileKind::Presentation => {
            if ext == "epub" {
                probe_epub(path)
            } else if matches!(ext.as_str(), "docx" | "xlsx" | "pptx") {
                probe_office_ooxml(path)
            } else {
                Vec::new()
            }
        }
        FileKind::Archive => probe_archive(path, &ext),
        FileKind::Code | FileKind::Text => {
            if ext == "desktop" {
                probe_desktop_entry(path)
            } else {
                probe_text_or_code(path, &ext)
            }
        }
        FileKind::Executable => probe_executable(path),
        FileKind::Font => probe_font(path),
        _ => {
            if ext == "epub" {
                probe_epub(path)
            } else if ext == "desktop" {
                probe_desktop_entry(path)
            } else {
                probe_executable(path)
            }
        }
    };

    sections
}

// ─── Media (Video / Audio) via ffprobe ───────────────────────────────────────

fn run_ffprobe_json(path: &Path) -> Option<serde_json::Value> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

fn json_str<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "N/A")
}

fn json_u64(v: &serde_json::Value, key: &str) -> Option<u64> {
    let x = v.get(key)?;
    if let Some(n) = x.as_u64() {
        Some(n)
    } else if let Some(s) = x.as_str() {
        s.trim().parse::<u64>().ok()
    } else {
        None
    }
}

fn json_f64(v: &serde_json::Value, key: &str) -> Option<f64> {
    let x = v.get(key)?;
    if let Some(n) = x.as_f64() {
        Some(n)
    } else if let Some(s) = x.as_str() {
        s.trim().parse::<f64>().ok()
    } else {
        None
    }
}

fn parse_rational_fps(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0/0" || trimmed == "N/A" {
        return None;
    }
    if let Some((num_s, den_s)) = trimmed.split_once('/') {
        let num = num_s.trim().parse::<f64>().ok()?;
        let den = den_s.trim().parse::<f64>().ok()?;
        if den <= 0.0 || num <= 0.0 {
            return None;
        }
        let fps = num / den;
        (fps.is_finite() && fps > 0.0 && fps < 10_000.0).then_some(fps)
    } else {
        let fps = trimmed.parse::<f64>().ok()?;
        (fps.is_finite() && fps > 0.0 && fps < 10_000.0).then_some(fps)
    }
}

fn format_fps(fps: f64) -> String {
    let rounded = fps.round();
    if (fps - rounded).abs() < 0.01 {
        format!("{rounded:.0} fps")
    } else if (fps - (fps * 100.0).round() / 100.0).abs() < 0.001 {
        format!("{fps:.2} fps")
    } else {
        format!("{fps:.3} fps")
    }
}

fn format_duration_secs(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return String::new();
    }
    let total = secs.round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn format_bitrate_bps(bps: u64) -> String {
    if bps == 0 {
        return String::new();
    }
    if bps >= 1_000_000 {
        format!("{:.2} Mbps", bps as f64 / 1_000_000.0)
    } else if bps >= 1_000 {
        format!("{} kbps", (bps + 500) / 1_000)
    } else {
        format!("{bps} bps")
    }
}

fn format_channels(channels: u64, layout: Option<&str>) -> String {
    if let Some(l) = layout {
        match l {
            "mono" => return "单声道 (1 ch)".to_owned(),
            "stereo" => return "立体声 (2 ch)".to_owned(),
            "5.1" | "5.1(side)" => return format!("5.1 声道 ({channels} ch)"),
            "7.1" => return format!("7.1 声道 ({channels} ch)"),
            _ => return format!("{l} ({channels} ch)"),
        }
    }
    match channels {
        1 => "单声道 (1 ch)".to_owned(),
        2 => "立体声 (2 ch)".to_owned(),
        6 => "5.1 声道 (6 ch)".to_owned(),
        8 => "7.1 声道 (8 ch)".to_owned(),
        n if n > 0 => format!("{n} 声道"),
        _ => String::new(),
    }
}

fn infer_bit_depth(pix_fmt: &str, bits_per_raw: Option<u64>) -> Option<u64> {
    if let Some(b) = bits_per_raw
        && b > 0
    {
        return Some(b);
    }
    let p = pix_fmt.to_ascii_lowercase();
    if p.contains("16le") || p.contains("16be") || p.contains("p16") {
        Some(16)
    } else if p.contains("12le") || p.contains("12be") || p.contains("p12") {
        Some(12)
    } else if p.contains("10le") || p.contains("10be") || p.contains("p10") {
        Some(10)
    } else if !p.is_empty() {
        Some(8)
    } else {
        None
    }
}

fn format_codec_label(stream: &serde_json::Value) -> String {
    let name = json_str(stream, "codec_name").unwrap_or("");
    let profile = json_str(stream, "profile").unwrap_or("");
    let long = json_str(stream, "codec_long_name").unwrap_or("");
    let mut main = name.to_ascii_uppercase();
    if !profile.is_empty() && !profile.eq_ignore_ascii_case("unknown") {
        if main.is_empty() {
            main = profile.to_owned();
        } else {
            main = format!("{main} ({profile})");
        }
    }
    if !long.is_empty() && !main.to_ascii_lowercase().contains(&long.to_ascii_lowercase()) {
        if main.is_empty() {
            long.to_owned()
        } else {
            format!("{main} · {long}")
        }
    } else {
        main
    }
}

fn probe_video(path: &Path) -> Vec<PropertySection> {
    let Some(json) = run_ffprobe_json(path) else {
        return Vec::new();
    };
    let format = json.get("format");
    let streams = json
        .get("streams")
        .and_then(|s| s.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let video_streams: Vec<&serde_json::Value> = streams
        .iter()
        .filter(|s| json_str(s, "codec_type") == Some("video"))
        .collect();
    let audio_streams: Vec<&serde_json::Value> = streams
        .iter()
        .filter(|s| json_str(s, "codec_type") == Some("audio"))
        .collect();
    let sub_streams: Vec<&serde_json::Value> = streams
        .iter()
        .filter(|s| json_str(s, "codec_type") == Some("subtitle"))
        .collect();

    let mut sections = Vec::new();

    if let Some(fmt) = format {
        let mut rows = Vec::new();
        let container = match (json_str(fmt, "format_long_name"), json_str(fmt, "format_name")) {
            (Some(long), Some(short)) => format!("{long} ({short})"),
            (Some(long), None) => long.to_owned(),
            (None, Some(short)) => short.to_owned(),
            (None, None) => String::new(),
        };
        if !container.is_empty() {
            rows.push(("容器格式".to_owned(), container));
        }
        if let Some(dur) = json_f64(fmt, "duration") {
            rows.push(("时长".to_owned(), format_duration_secs(dur)));
        }
        if let Some(br) = json_u64(fmt, "bit_rate") {
            rows.push(("总码率".to_owned(), format_bitrate_bps(br)));
        }
        let mut track_parts = Vec::new();
        if !video_streams.is_empty() {
            track_parts.push(format!("{} 视频", video_streams.len()));
        }
        if !audio_streams.is_empty() {
            track_parts.push(format!("{} 音频", audio_streams.len()));
        }
        if !sub_streams.is_empty() {
            track_parts.push(format!("{} 字幕", sub_streams.len()));
        }
        if !track_parts.is_empty() {
            rows.push(("轨道数".to_owned(), track_parts.join(" · ")));
        }
        if let Some(sec) = PropertySection::new("容器信息", rows) {
            sections.push(sec);
        }
    }

    if let Some(vs) = video_streams.first() {
        let mut rows = Vec::new();
        let codec = format_codec_label(vs);
        if !codec.is_empty() {
            rows.push(("编码器".to_owned(), codec));
        }
        if let (Some(w), Some(h)) = (json_u64(vs, "width"), json_u64(vs, "height")) {
            let dar = json_str(vs, "display_aspect_ratio")
                .filter(|d| *d != "0:1")
                .map(|d| format!(" ({d})"))
                .unwrap_or_default();
            rows.push(("分辨率".to_owned(), format!("{w} × {h}{dar}")));
        }
        let fps = json_str(vs, "avg_frame_rate")
            .and_then(parse_rational_fps)
            .or_else(|| json_str(vs, "r_frame_rate").and_then(parse_rational_fps));
        if let Some(fps) = fps {
            rows.push(("帧速率".to_owned(), format_fps(fps)));
        }
        if let Some(br) = json_u64(vs, "bit_rate") {
            rows.push(("视频码率".to_owned(), format_bitrate_bps(br)));
        }
        if let Some(pix) = json_str(vs, "pix_fmt") {
            let depth = infer_bit_depth(pix, json_u64(vs, "bits_per_raw_sample"));
            let val = match depth {
                Some(b) => format!("{pix} ({b}-bit)"),
                None => pix.to_owned(),
            };
            rows.push(("像素格式".to_owned(), val));
        }
        let color_space = json_str(vs, "color_space");
        let color_prim = json_str(vs, "color_primaries");
        let color_trc = json_str(vs, "color_transfer");
        let mut cparts = Vec::new();
        if let Some(cs) = color_space {
            cparts.push(cs.to_owned());
        }
        if let Some(cp) = color_prim
            && Some(cp) != color_space
        {
            cparts.push(cp.to_owned());
        }
        if let Some(trc) = color_trc {
            let hdr_tag = match trc {
                "smpte2084" => "HDR10 / PQ",
                "arib-std-b67" => "HLG",
                _ => trc,
            };
            cparts.push(hdr_tag.to_owned());
        }
        if !cparts.is_empty() {
            rows.push(("色彩 / 动态范围".to_owned(), cparts.join(" · ")));
        }
        if let Some(sec) = PropertySection::new("视频轨道", rows) {
            sections.push(sec);
        }
    }

    if !audio_streams.is_empty() || !sub_streams.is_empty() {
        let mut rows = Vec::new();
        if let Some(aus) = audio_streams.first() {
            let codec = format_codec_label(aus);
            if !codec.is_empty() {
                rows.push(("音频编码器".to_owned(), codec));
            }
            if let Some(sr) = json_u64(aus, "sample_rate") {
                rows.push(("采样率".to_owned(), format!("{:.1} kHz", sr as f64 / 1000.0)));
            }
            if let Some(ch) = json_u64(aus, "channels") {
                let text = format_channels(ch, json_str(aus, "channel_layout"));
                rows.push(("声道".to_owned(), text));
            }
            if let Some(br) = json_u64(aus, "bit_rate") {
                rows.push(("音频码率".to_owned(), format_bitrate_bps(br)));
            }
            if let Some(lang) = find_tag_ci(aus.get("tags"), &["language"]) {
                rows.push(("音频语言".to_owned(), lang.to_owned()));
            }
        }
        if !sub_streams.is_empty() {
            let descs: Vec<String> = sub_streams
                .iter()
                .take(6)
                .map(|ss| {
                    let lang = find_tag_ci(ss.get("tags"), &["language"]).unwrap_or("未知");
                    let codec = json_str(ss, "codec_name").unwrap_or("sub");
                    format!("{lang} ({codec})")
                })
                .collect();
            let suffix = if sub_streams.len() > 6 { " …" } else { "" };
            rows.push((
                "字幕轨道".to_owned(),
                format!("{} 条：{}{} ", sub_streams.len(), descs.join(", "), suffix)
                    .trim()
                    .to_owned(),
            ));
        }
        if let Some(sec) = PropertySection::new("音频与字幕轨道", rows) {
            sections.push(sec);
        }
    }

    sections
}

fn find_tag_ci<'a>(tags: Option<&'a serde_json::Value>, keys: &[&str]) -> Option<&'a str> {
    let obj = tags?.as_object()?;
    for target in keys {
        for (k, v) in obj {
            if k.eq_ignore_ascii_case(target)
                && let Some(s) = v.as_str()
            {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed);
                }
            }
        }
    }
    None
}

fn probe_audio(path: &Path) -> Vec<PropertySection> {
    let Some(json) = run_ffprobe_json(path) else {
        return Vec::new();
    };
    let format = json.get("format");
    let audio_stream = json
        .get("streams")
        .and_then(|s| s.as_array())
        .and_then(|arr| arr.iter().find(|s| json_str(s, "codec_type") == Some("audio")));

    let mut sections = Vec::new();
    let mut rows = Vec::new();
    if let Some(fmt) = format {
        let container = match (json_str(fmt, "format_long_name"), json_str(fmt, "format_name")) {
            (Some(long), Some(short)) => format!("{long} ({short})"),
            (Some(long), None) => long.to_owned(),
            (None, Some(short)) => short.to_owned(),
            (None, None) => String::new(),
        };
        if !container.is_empty() {
            rows.push(("容器格式".to_owned(), container));
        }
    }
    if let Some(aus) = audio_stream {
        let codec = format_codec_label(aus);
        if !codec.is_empty() {
            rows.push(("编码器".to_owned(), codec));
        }
    }
    if let Some(dur) = format
        .and_then(|f| json_f64(f, "duration"))
        .or_else(|| audio_stream.and_then(|s| json_f64(s, "duration")))
    {
        rows.push(("时长".to_owned(), format_duration_secs(dur)));
    }
    if let Some(br) = audio_stream
        .and_then(|s| json_u64(s, "bit_rate"))
        .or_else(|| format.and_then(|f| json_u64(f, "bit_rate")))
    {
        rows.push(("码率".to_owned(), format_bitrate_bps(br)));
    }
    if let Some(aus) = audio_stream {
        if let Some(sr) = json_u64(aus, "sample_rate") {
            rows.push(("采样率".to_owned(), format!("{:.1} kHz", sr as f64 / 1000.0)));
        }
        let bits = json_u64(aus, "bits_per_raw_sample")
            .filter(|&b| b > 0)
            .or_else(|| json_u64(aus, "bits_per_sample").filter(|&b| b > 0));
        if let Some(b) = bits {
            rows.push(("位深度".to_owned(), format!("{b}-bit")));
        }
        if let Some(ch) = json_u64(aus, "channels") {
            rows.push((
                "声道".to_owned(),
                format_channels(ch, json_str(aus, "channel_layout")),
            ));
        }
    }
    if let Some(sec) = PropertySection::new("音频信息", rows) {
        sections.push(sec);
    }

    let fmt_tags = format.and_then(|f| f.get("tags"));
    let str_tags = audio_stream.and_then(|s| s.get("tags"));
    let lookup = |keys: &[&str]| {
        find_tag_ci(fmt_tags, keys)
            .or_else(|| find_tag_ci(str_tags, keys))
            .map(str::to_owned)
    };
    let mut tag_rows = Vec::new();
    if let Some(v) = lookup(&["title"]) {
        tag_rows.push(("标题".to_owned(), v));
    }
    if let Some(v) = lookup(&["artist", "album_artist"]) {
        tag_rows.push(("艺术家".to_owned(), v));
    }
    if let Some(v) = lookup(&["album"]) {
        tag_rows.push(("专辑".to_owned(), v));
    }
    if let Some(v) = lookup(&["date", "year"]) {
        tag_rows.push(("年份".to_owned(), v));
    }
    if let Some(v) = lookup(&["track"]) {
        tag_rows.push(("曲目".to_owned(), v));
    }
    if let Some(v) = lookup(&["genre"]) {
        tag_rows.push(("流派".to_owned(), v));
    }
    if let Some(sec) = PropertySection::new("音乐标签", tag_rows) {
        sections.push(sec);
    }
    sections
}

// ─── Images + EXIF ───────────────────────────────────────────────────────────

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.max(1)
}

fn format_aspect_ratio(w: u32, h: u32) -> String {
    if w == 0 || h == 0 {
        return String::new();
    }
    let g = gcd(w, h);
    let rw = w / g;
    let rh = h / g;
    if rw <= 64 && rh <= 64 {
        format!("{rw}:{rh}")
    } else {
        format!("{:.2}:1", f64::from(w) / f64::from(h))
    }
}

fn format_color_type(ct: image::ColorType) -> &'static str {
    match ct {
        image::ColorType::L8 => "灰度 8-bit",
        image::ColorType::La8 => "灰度 + Alpha 8-bit",
        image::ColorType::Rgb8 => "RGB 8-bit",
        image::ColorType::Rgba8 => "RGBA 8-bit（含透明通道）",
        image::ColorType::L16 => "灰度 16-bit",
        image::ColorType::La16 => "灰度 + Alpha 16-bit",
        image::ColorType::Rgb16 => "RGB 16-bit",
        image::ColorType::Rgba16 => "RGBA 16-bit（含透明通道）",
        image::ColorType::Rgb32F => "RGB 32-bit 浮点",
        image::ColorType::Rgba32F => "RGBA 32-bit 浮点（含透明通道）",
        _ => "未知",
    }
}

fn extract_svg_attr(tag: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=");
    let idx = tag.find(&needle)?;
    let rest = tag.get(idx + needle.len()..)?.trim_start();
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let inner = rest.get(quote.len_utf8()..)?;
    let end = inner.find(quote)?;
    let val = inner.get(..end)?.trim();
    (!val.is_empty()).then(|| val.to_owned())
}

fn probe_svg(path: &Path) -> Vec<PropertySection> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut buf = vec![0u8; 64 * 1024];
    let n = file.read(&mut buf).unwrap_or(0);
    let text = String::from_utf8_lossy(&buf[..n]);
    let Some(start) = text.find("<svg") else {
        return Vec::new();
    };
    let rest = &text[start..];
    let end = rest.find('>').unwrap_or(rest.len());
    let tag = &rest[..end];
    let mut rows = vec![("格式".to_owned(), "SVG 矢量图".to_owned())];
    if let (Some(w), Some(h)) = (extract_svg_attr(tag, "width"), extract_svg_attr(tag, "height")) {
        rows.push(("尺寸".to_owned(), format!("{w} × {h}")));
    }
    if let Some(vb) = extract_svg_attr(tag, "viewBox") {
        rows.push(("viewBox".to_owned(), vb));
    }
    PropertySection::new("图像信息", rows).into_iter().collect()
}

fn probe_image(path: &Path, ext: &str) -> Vec<PropertySection> {
    if ext == "svg" {
        return probe_svg(path);
    }

    let mut sections = Vec::new();
    let decoded = image::ImageReader::open(path)
        .ok()
        .and_then(|r| r.with_guessed_format().ok())
        .and_then(|r| {
            let fmt = r.format();
            let mut dec = r.into_decoder().ok()?;
            let dims = image::ImageDecoder::dimensions(&dec);
            let ct = image::ImageDecoder::color_type(&dec);
            let exif = image::ImageDecoder::exif_metadata(&mut dec).ok().flatten();
            Some((fmt, dims, ct, exif))
        });

    if let Some((fmt, (w, h), ct, exif_bytes)) = decoded {
        let mut rows = Vec::new();
        if let Some(f) = fmt {
            rows.push(("格式".to_owned(), format!("{f:?}").to_ascii_uppercase()));
        }
        let mp = (f64::from(w) * f64::from(h)) / 1_000_000.0;
        let mp_str = if mp >= 0.1 {
            format!(" ({mp:.1} MP)")
        } else {
            String::new()
        };
        rows.push(("分辨率".to_owned(), format!("{w} × {h}{mp_str}")));
        let ar = format_aspect_ratio(w, h);
        if !ar.is_empty() {
            rows.push(("宽高比".to_owned(), ar));
        }
        rows.push(("色彩类型".to_owned(), format_color_type(ct).to_owned()));
        if let Some(sec) = PropertySection::new("图像信息", rows) {
            sections.push(sec);
        }

        if let Some(raw) = exif_bytes {
            let stripped = raw.strip_prefix(b"Exif\0\0").unwrap_or(&raw);
            if let Some(info) = arke_core::exif::parse(stripped) {
                let mut erows = Vec::new();
                if let Some(v) = info.taken {
                    erows.push(("拍摄时间".to_owned(), v));
                }
                if let Some(v) = info.camera {
                    erows.push(("相机".to_owned(), v));
                }
                if let Some(v) = info.lens {
                    erows.push(("镜头".to_owned(), v));
                }
                if let Some(v) = info.exposure {
                    erows.push(("曝光参数".to_owned(), v));
                }
                if let Some(sec) = PropertySection::new("拍摄信息 (EXIF)", erows) {
                    sections.push(sec);
                }
            }
        }
    } else if let Some(json) = run_ffprobe_json(path) {
        if let Some(vs) = json
            .get("streams")
            .and_then(|s| s.as_array())
            .and_then(|arr| arr.iter().find(|s| json_str(s, "codec_type") == Some("video")))
        {
            let mut rows = Vec::new();
            let codec = format_codec_label(vs);
            if !codec.is_empty() {
                rows.push(("格式 / 编码".to_owned(), codec));
            }
            if let (Some(w), Some(h)) = (json_u64(vs, "width"), json_u64(vs, "height")) {
                rows.push(("分辨率".to_owned(), format!("{w} × {h}")));
            }
            if let Some(pix) = json_str(vs, "pix_fmt") {
                rows.push(("像素格式".to_owned(), pix.to_owned()));
            }
            if let Some(sec) = PropertySection::new("图像信息", rows) {
                sections.push(sec);
            }
        }
    }

    sections
}

// ─── PDF via pdfinfo ─────────────────────────────────────────────────────────

fn probe_pdf(path: &Path) -> Vec<PropertySection> {
    let Ok(output) = Command::new("pdfinfo")
        .arg(path)
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut rows = Vec::new();
    let wanted = [
        ("Pages", "页数"),
        ("Page size", "页面尺寸"),
        ("PDF version", "PDF 版本"),
        ("Title", "标题"),
        ("Author", "作者"),
        ("Creator", "创建程序"),
        ("Producer", "生成工具"),
        ("Encrypted", "加密"),
    ];
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if val.is_empty() {
            continue;
        }
        if let Some((_, label)) = wanted.iter().find(|(src, _)| *src == key) {
            rows.push(((*label).to_owned(), val.to_owned()));
        }
    }
    PropertySection::new("PDF 文档", rows).into_iter().collect()
}

// ─── Office OOXML & EPUB via zip ─────────────────────────────────────────────

fn read_zip_entry_string(
    archive: &mut zip::ZipArchive<std::fs::File>,
    name: &str,
    max_bytes: u64,
) -> Option<String> {
    let entry = archive.by_name(name).ok()?;
    let mut text = String::new();
    entry.take(max_bytes).read_to_string(&mut text).ok()?;
    Some(text)
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let mut search = xml;
    while let Some(pos) = search.find(&open) {
        let after = search.get(pos + open.len()..)?;
        let next = after.chars().next()?;
        if !matches!(next, '>' | ' ' | '\t' | '\n' | '\r' | '/') {
            search = after;
            continue;
        }
        let gt = after.find('>')?;
        if after.get(..gt)?.trim_end().ends_with('/') {
            return None;
        }
        let body = after.get(gt + 1..)?;
        let close = format!("</{tag}>");
        let end = body.find(&close)?;
        let val = body
            .get(..end)?
            .trim()
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'");
        return (!val.is_empty()).then_some(val);
    }
    None
}

fn probe_office_ooxml(path: &Path) -> Vec<PropertySection> {
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let Ok(mut archive) = zip::ZipArchive::new(file) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    if let Some(core) = read_zip_entry_string(&mut archive, "docProps/core.xml", 256 * 1024) {
        if let Some(v) = extract_xml_tag(&core, "dc:title") {
            rows.push(("标题".to_owned(), v));
        }
        if let Some(v) = extract_xml_tag(&core, "dc:creator") {
            rows.push(("作者".to_owned(), v));
        }
        if let Some(v) = extract_xml_tag(&core, "cp:lastModifiedBy") {
            rows.push(("最后修改者".to_owned(), v));
        }
    }
    if let Some(app) = read_zip_entry_string(&mut archive, "docProps/app.xml", 256 * 1024) {
        if let Some(v) = extract_xml_tag(&app, "Pages") {
            rows.push(("页数".to_owned(), v));
        }
        if let Some(v) = extract_xml_tag(&app, "Slides") {
            rows.push(("幻灯片数".to_owned(), v));
        }
        if let Some(v) = extract_xml_tag(&app, "Words") {
            rows.push(("词数".to_owned(), v));
        }
        if let Some(v) = extract_xml_tag(&app, "Characters") {
            rows.push(("字符数".to_owned(), v));
        }
        if let Some(v) = extract_xml_tag(&app, "Application") {
            rows.push(("创建程序".to_owned(), v));
        }
    }
    PropertySection::new("文档信息", rows).into_iter().collect()
}

fn extract_opf_path(container_xml: &str) -> Option<String> {
    let idx = container_xml.find("full-path=")?;
    let rest = container_xml.get(idx + "full-path=".len()..)?;
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let inner = rest.get(quote.len_utf8()..)?;
    let end = inner.find(quote)?;
    let path = inner.get(..end)?.trim();
    (!path.is_empty()).then(|| path.to_owned())
}

fn probe_epub(path: &Path) -> Vec<PropertySection> {
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let Ok(mut archive) = zip::ZipArchive::new(file) else {
        return Vec::new();
    };
    let Some(container) =
        read_zip_entry_string(&mut archive, "META-INF/container.xml", 64 * 1024)
    else {
        return Vec::new();
    };
    let Some(opf_path) = extract_opf_path(&container) else {
        return Vec::new();
    };
    let Some(opf) = read_zip_entry_string(&mut archive, &opf_path, 512 * 1024) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    if let Some(v) = extract_xml_tag(&opf, "dc:title") {
        rows.push(("书名".to_owned(), v));
    }
    if let Some(v) = extract_xml_tag(&opf, "dc:creator") {
        rows.push(("作者".to_owned(), v));
    }
    if let Some(v) = extract_xml_tag(&opf, "dc:language") {
        rows.push(("语言".to_owned(), v));
    }
    if let Some(v) = extract_xml_tag(&opf, "dc:publisher") {
        rows.push(("出版商".to_owned(), v));
    }
    PropertySection::new("电子书信息", rows).into_iter().collect()
}

// ─── Archives (ZIP pure-Rust / others via 7z) ────────────────────────────────

fn probe_zip_archive(path: &Path) -> Vec<PropertySection> {
    use std::collections::BTreeSet;

    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let compressed_file_size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let Ok(mut archive) = zip::ZipArchive::new(file) else {
        return Vec::new();
    };

    let total = archive.len().min(50_000);
    let mut files = 0u64;
    let mut dirs = 0u64;
    let mut raw_bytes = 0u64;
    let mut compressed_bytes = 0u64;
    let mut encrypted = false;
    let mut methods = BTreeSet::new();

    for i in 0..total {
        let Ok(entry) = archive.by_index_raw(i) else {
            continue;
        };
        if entry.is_dir() {
            dirs += 1;
        } else {
            files += 1;
            raw_bytes = raw_bytes.saturating_add(entry.size());
            compressed_bytes = compressed_bytes.saturating_add(entry.compressed_size());
            methods.insert(format!("{:?}", entry.compression()));
        }
        if entry.encrypted() {
            encrypted = true;
        }
    }

    let mut rows = vec![
        ("格式".to_owned(), "ZIP 压缩包".to_owned()),
        ("文件数".to_owned(), files.to_string()),
        ("文件夹数".to_owned(), dirs.to_string()),
        ("压缩前大小".to_owned(), format_size(raw_bytes)),
    ];
    let denom = if compressed_bytes > 0 {
        compressed_bytes
    } else {
        compressed_file_size
    };
    if raw_bytes > 0 && denom > 0 {
        let ratio = (denom as f64 / raw_bytes as f64) * 100.0;
        let saved = (100.0 - ratio).max(0.0);
        rows.push(("压缩率".to_owned(), format!("{ratio:.1}%（节省 {saved:.1}%）")));
    }
    if !methods.is_empty() {
        let m: Vec<String> = methods.into_iter().take(4).collect();
        rows.push(("压缩算法".to_owned(), m.join(", ")));
    }
    rows.push(("加密".to_owned(), if encrypted { "是" } else { "否" }.to_owned()));
    if archive.len() > 50_000 {
        rows.push(("备注".to_owned(), "仅统计前 50,000 个条目".to_owned()));
    }
    PropertySection::new("压缩包信息", rows).into_iter().collect()
}

#[cfg(not(windows))]
fn probe_archive_7z(path: &Path) -> Vec<PropertySection> {
    let Some(bin) = crate::sys::find_7z_bin() else {
        return Vec::new();
    };
    let Ok(output) = Command::new(bin)
        .args(["l", "-slt"])
        .arg(path)
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let raw = &output.stdout[..output.stdout.len().min(4 * 1024 * 1024)];
    let text = String::from_utf8_lossy(raw);
    let mut archive_type: Option<String> = None;
    let mut method: Option<String> = None;
    let mut in_entries = false;
    let mut files = 0u64;
    let mut dirs = 0u64;
    let mut raw_bytes = 0u64;
    let mut packed_bytes = 0u64;
    let mut encrypted = false;
    let mut cur_is_dir = false;
    let mut cur_size = 0u64;
    let mut cur_packed = 0u64;
    let mut has_cur = false;

    let flush = |has: &mut bool,
                 is_d: &mut bool,
                 sz: &mut u64,
                 pk: &mut u64,
                 f: &mut u64,
                 d: &mut u64,
                 tot: &mut u64,
                 ptot: &mut u64| {
        if *has {
            if *is_d {
                *d += 1;
            } else {
                *f += 1;
                *tot = tot.saturating_add(*sz);
                *ptot = ptot.saturating_add(*pk);
            }
            *has = false;
            *is_d = false;
            *sz = 0;
            *pk = 0;
        }
    };

    for line in text.lines() {
        let t = line.trim();
        if t == "----------" {
            in_entries = true;
            continue;
        }
        if !in_entries {
            if let Some(v) = t.strip_prefix("Type = ") {
                archive_type = Some(v.trim().to_owned());
            } else if let Some(v) = t.strip_prefix("Method = ") {
                method = Some(v.trim().to_owned());
            }
            continue;
        }
        if t.is_empty() {
            flush(
                &mut has_cur,
                &mut cur_is_dir,
                &mut cur_size,
                &mut cur_packed,
                &mut files,
                &mut dirs,
                &mut raw_bytes,
                &mut packed_bytes,
            );
            continue;
        }
        if t.starts_with("Path = ") {
            has_cur = true;
        } else if let Some(v) = t.strip_prefix("Folder = ") {
            cur_is_dir = v.trim() == "+";
        } else if let Some(v) = t.strip_prefix("Attributes = ") {
            if v.trim().starts_with('D') {
                cur_is_dir = true;
            }
        } else if let Some(v) = t.strip_prefix("Size = ") {
            cur_size = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = t.strip_prefix("Packed Size = ") {
            cur_packed = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = t.strip_prefix("Encrypted = ") {
            if v.trim() == "+" {
                encrypted = true;
            }
        } else if method.is_none()
            && let Some(v) = t.strip_prefix("Method = ")
        {
            method = Some(v.trim().to_owned());
        }
    }
    flush(
        &mut has_cur,
        &mut cur_is_dir,
        &mut cur_size,
        &mut cur_packed,
        &mut files,
        &mut dirs,
        &mut raw_bytes,
        &mut packed_bytes,
    );

    if files == 0 && dirs == 0 && archive_type.is_none() {
        return Vec::new();
    }
    let mut rows = Vec::new();
    if let Some(ty) = archive_type {
        rows.push(("格式".to_owned(), ty));
    }
    rows.push(("文件数".to_owned(), files.to_string()));
    rows.push(("文件夹数".to_owned(), dirs.to_string()));
    if raw_bytes > 0 {
        rows.push(("压缩前大小".to_owned(), format_size(raw_bytes)));
        if packed_bytes > 0 {
            let ratio = (packed_bytes as f64 / raw_bytes as f64) * 100.0;
            let saved = (100.0 - ratio).max(0.0);
            rows.push(("压缩率".to_owned(), format!("{ratio:.1}%（节省 {saved:.1}%）")));
        }
    }
    if let Some(m) = method
        && !m.is_empty()
    {
        rows.push(("压缩算法".to_owned(), m));
    }
    rows.push(("加密".to_owned(), if encrypted { "是" } else { "否" }.to_owned()));
    PropertySection::new("压缩包信息", rows).into_iter().collect()
}

fn probe_archive(path: &Path, ext: &str) -> Vec<PropertySection> {
    if ext == "zip" {
        return probe_zip_archive(path);
    }
    #[cfg(not(windows))]
    {
        probe_archive_7z(path)
    }
    #[cfg(windows)]
    {
        Vec::new()
    }
}

// ─── Code & Text ─────────────────────────────────────────────────────────────

fn language_for_ext(ext: &str) -> Option<&'static str> {
    let lang = match ext {
        "rs" => "Rust",
        "py" | "pyw" => "Python",
        "js" | "mjs" | "cjs" => "JavaScript",
        "ts" | "mts" | "cts" => "TypeScript",
        "jsx" => "JSX",
        "tsx" => "TSX",
        "c" | "h" => "C",
        "cc" | "cpp" | "cxx" | "hpp" | "hxx" => "C++",
        "go" => "Go",
        "java" => "Java",
        "kt" | "kts" => "Kotlin",
        "swift" => "Swift",
        "sh" | "bash" | "zsh" => "Shell 脚本",
        "ps1" => "PowerShell",
        "html" | "htm" => "HTML",
        "css" => "CSS",
        "scss" | "sass" => "SCSS/Sass",
        "json" | "jsonc" => "JSON",
        "toml" => "TOML",
        "yaml" | "yml" => "YAML",
        "xml" | "svg" => "XML",
        "sql" => "SQL",
        "md" | "markdown" => "Markdown",
        "ini" | "cfg" | "conf" => "配置文件",
        "txt" => "纯文本",
        "log" => "日志",
        "csv" => "CSV",
        _ => return None,
    };
    Some(lang)
}

fn inspect_text_bytes(bytes: &[u8]) -> (&'static str, &'static str, usize, usize, usize) {
    let (encoding, text_slice) = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        ("UTF-8 (BOM)", &bytes[3..])
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        ("UTF-16 LE", &bytes[2..])
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        ("UTF-16 BE", &bytes[2..])
    } else if bytes.is_ascii() {
        ("ASCII", bytes)
    } else if std::str::from_utf8(bytes).is_ok() {
        ("UTF-8", bytes)
    } else {
        ("非 UTF-8", bytes)
    };

    let mut crlf = 0usize;
    let mut lf = 0usize;
    let mut cr = 0usize;
    let mut i = 0;
    while i < text_slice.len() {
        match text_slice[i] {
            b'\r' => {
                if text_slice.get(i + 1) == Some(&b'\n') {
                    crlf += 1;
                    i += 1;
                } else {
                    cr += 1;
                }
            }
            b'\n' => lf += 1,
            _ => {}
        }
        i += 1;
    }
    let eol = match (crlf > 0, lf > 0, cr > 0) {
        (true, false, false) => "CRLF (\\r\\n)",
        (false, true, false) => "LF (\\n)",
        (false, false, true) => "CR (\\r)",
        (false, false, false) => "无换行",
        _ => "混合",
    };

    let decoded = if encoding == "UTF-16 LE" {
        let units: Vec<u16> = text_slice
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if encoding == "UTF-16 BE" {
        let units: Vec<u16> = text_slice
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(text_slice).into_owned()
    };

    let total_lines = if decoded.is_empty() {
        0
    } else {
        decoded.lines().count()
    };
    let non_empty_lines = decoded.lines().filter(|l| !l.trim().is_empty()).count();
    let chars = decoded.chars().count();

    (encoding, eol, total_lines, non_empty_lines, chars)
}

fn probe_text_or_code(path: &Path, ext: &str) -> Vec<PropertySection> {
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let max_full = 4 * 1024 * 1024u64;
    let sampled = file_len > max_full;
    let to_read = if sampled {
        256 * 1024usize
    } else {
        usize::try_from(file_len).unwrap_or(0)
    };
    let mut buf = Vec::with_capacity(to_read);
    if file.take(to_read as u64).read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let (encoding, eol, lines, non_empty, chars) = inspect_text_bytes(&buf);
    let mut rows = Vec::new();
    if let Some(lang) = language_for_ext(ext) {
        rows.push(("语言 / 格式".to_owned(), lang.to_owned()));
    }
    rows.push(("字符编码".to_owned(), encoding.to_owned()));
    rows.push(("换行符".to_owned(), eol.to_owned()));
    if sampled && !buf.is_empty() {
        let scale = file_len as f64 / buf.len() as f64;
        rows.push((
            "总行数".to_owned(),
            format!("≈ {}（估算）", (lines as f64 * scale).round() as u64),
        ));
        rows.push((
            "非空行数".to_owned(),
            format!("≈ {}（估算）", (non_empty as f64 * scale).round() as u64),
        ));
        rows.push((
            "字符数".to_owned(),
            format!("≈ {}（估算）", (chars as f64 * scale).round() as u64),
        ));
    } else {
        rows.push(("总行数".to_owned(), lines.to_string()));
        rows.push(("非空行数".to_owned(), non_empty.to_string()));
        rows.push(("字符数".to_owned(), chars.to_string()));
    }
    PropertySection::new("文本 / 代码信息", rows)
        .into_iter()
        .collect()
}

// ─── Executables / Binaries (ELF, PE, Shebang) ───────────────────────────────

fn read_u16_e(buf: &[u8], off: usize, le: bool) -> Option<u16> {
    let b: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(if le {
        u16::from_le_bytes(b)
    } else {
        u16::from_be_bytes(b)
    })
}

fn read_u32_e(buf: &[u8], off: usize, le: bool) -> Option<u32> {
    let b: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(if le {
        u32::from_le_bytes(b)
    } else {
        u32::from_be_bytes(b)
    })
}

fn read_u64_e(buf: &[u8], off: usize, le: bool) -> Option<u64> {
    let b: [u8; 8] = buf.get(off..off + 8)?.try_into().ok()?;
    Some(if le {
        u64::from_le_bytes(b)
    } else {
        u64::from_be_bytes(b)
    })
}

fn parse_elf_info(buf: &[u8]) -> Option<Vec<(String, String)>> {
    if buf.len() < 52 || &buf[..4] != b"\x7FELF" {
        return None;
    }
    let is_64 = match buf[4] {
        1 => false,
        2 => {
            if buf.len() < 64 {
                return None;
            }
            true
        }
        _ => return None,
    };
    let le = match buf[5] {
        1 => true,
        2 => false,
        _ => return None,
    };
    let e_type = read_u16_e(buf, 16, le)?;
    let e_machine = read_u16_e(buf, 18, le)?;
    let arch = match e_machine {
        0x03 => "x86 (32-bit)",
        0x28 => "ARM",
        0x3E => "x86_64",
        0xB7 => "AArch64 (ARM64)",
        0xF3 => "RISC-V",
        0x08 => "MIPS",
        0x14 => "PowerPC",
        0x15 => "PowerPC64",
        _ => "未知架构",
    };

    let (e_phoff, e_phentsize, e_phnum) = if is_64 {
        (
            read_u64_e(buf, 32, le)?,
            read_u16_e(buf, 54, le)?,
            read_u16_e(buf, 56, le)?,
        )
    } else {
        (
            u64::from(read_u32_e(buf, 28, le)?),
            read_u16_e(buf, 42, le)?,
            read_u16_e(buf, 44, le)?,
        )
    };

    let mut interp: Option<String> = None;
    let entsize = usize::from(e_phentsize);
    let count = usize::from(e_phnum).min(64);
    if e_phoff > 0 && entsize >= if is_64 { 56 } else { 32 } {
        let base = usize::try_from(e_phoff).unwrap_or(buf.len());
        for i in 0..count {
            let off = base.saturating_add(i.saturating_mul(entsize));
            let Some(chunk) = buf.get(off..off.saturating_add(entsize)) else {
                break;
            };
            if read_u32_e(chunk, 0, le) == Some(3) {
                let (p_off, p_sz) = if is_64 {
                    (
                        read_u64_e(chunk, 8, le).and_then(|v| usize::try_from(v).ok()),
                        read_u64_e(chunk, 32, le).and_then(|v| usize::try_from(v).ok()),
                    )
                } else {
                    (
                        read_u32_e(chunk, 4, le).map(|v| v as usize),
                        read_u32_e(chunk, 16, le).map(|v| v as usize),
                    )
                };
                if let (Some(o), Some(s)) = (p_off, p_sz)
                    && let Some(slice) = buf.get(o..o.saturating_add(s))
                {
                    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
                    let text = String::from_utf8_lossy(&slice[..end]).trim().to_owned();
                    if !text.is_empty() {
                        interp = Some(text);
                    }
                }
                break;
            }
        }
    }

    let kind_label = match e_type {
        2 => "可执行文件 (ET_EXEC)",
        3 if interp.is_some() => "PIE 可执行文件 (ET_DYN)",
        3 => "共享库 / PIE (ET_DYN)",
        1 => "可重定位目标文件 (ET_REL)",
        4 => "核心转储 (ET_CORE)",
        _ => "ELF 二进制",
    };

    let mut rows = vec![
        (
            "格式".to_owned(),
            format!("ELF {}", if is_64 { "64-bit" } else { "32-bit" }),
        ),
        ("类型".to_owned(), kind_label.to_owned()),
        ("架构".to_owned(), arch.to_owned()),
        (
            "字节序".to_owned(),
            if le { "小端 (LE)" } else { "大端 (BE)" }.to_owned(),
        ),
    ];
    if let Some(loader) = interp {
        rows.push(("动态链接器".to_owned(), loader));
    } else if e_type == 2 {
        rows.push(("链接方式".to_owned(), "静态链接".to_owned()));
    }
    Some(rows)
}

fn parse_pe_info(buf: &[u8]) -> Option<Vec<(String, String)>> {
    if buf.len() < 64 || &buf[..2] != b"MZ" {
        return None;
    }
    let pe_off = usize::try_from(read_u32_e(buf, 0x3C, true)?).ok()?;
    if buf.get(pe_off..pe_off + 4)? != b"PE\0\0" {
        return None;
    }
    let machine = read_u16_e(buf, pe_off + 4, true)?;
    let opt_magic = read_u16_e(buf, pe_off + 24, true).unwrap_or(0);
    let pe_kind = match opt_magic {
        0x010B => "PE32 (32-bit)",
        0x020B => "PE32+ (64-bit)",
        _ => "PE",
    };
    let arch = match machine {
        0x014C => "x86",
        0x8664 => "x86_64",
        0xAA64 => "ARM64",
        0x01C0..=0x01C4 => "ARM",
        _ => "未知架构",
    };
    Some(vec![
        ("格式".to_owned(), pe_kind.to_owned()),
        ("架构".to_owned(), arch.to_owned()),
    ])
}

fn probe_executable(path: &Path) -> Vec<PropertySection> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut buf = vec![0u8; 4096];
    let n = file.read(&mut buf).unwrap_or(0);
    let slice = &buf[..n];

    let rows = if let Some(r) = parse_elf_info(slice) {
        r
    } else if let Some(r) = parse_pe_info(slice) {
        r
    } else if slice.starts_with(b"#!") {
        let end = slice
            .iter()
            .position(|&b| b == b'\n' || b == b'\r')
            .unwrap_or(slice.len());
        let shebang = String::from_utf8_lossy(&slice[2..end]).trim().to_owned();
        if shebang.is_empty() {
            return Vec::new();
        }
        vec![
            ("格式".to_owned(), "脚本 (Shebang)".to_owned()),
            ("解释器".to_owned(), shebang),
        ]
    } else {
        return Vec::new();
    };

    PropertySection::new("程序 / 二进制信息", rows)
        .into_iter()
        .collect()
}

// ─── Fonts (pure-Rust SFNT header reader) ────────────────────────────────────

fn decode_sfnt_name(raw: &[u8], platform_id: u16) -> Option<String> {
    let s = if platform_id == 0 || platform_id == 3 {
        let units: Vec<u16> = raw
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(raw).into_owned()
    };
    let trimmed = s.trim().trim_matches('\0');
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn parse_sfnt_font(bytes: &[u8]) -> Option<Vec<(String, String)>> {
    if bytes.len() < 12 {
        return None;
    }
    let sig = &bytes[..4];
    let format = match sig {
        b"\x00\x01\x00\x00" | b"true" => "TrueType (TTF)",
        b"OTTO" => "OpenType (CFF)",
        b"ttcf" => "TrueType Collection (TTC)",
        b"wOFF" => "WOFF",
        b"wOF2" => "WOFF2",
        _ => return None,
    };
    let mut rows = vec![("格式".to_owned(), format.to_owned())];
    if matches!(sig, b"ttcf" | b"wOFF" | b"wOF2") {
        if sig == b"ttcf"
            && let Some(num_fonts) = read_u32_e(bytes, 8, false)
        {
            rows.push(("包含字体数".to_owned(), num_fonts.to_string()));
        }
        return Some(rows);
    }

    let num_tables = usize::from(read_u16_e(bytes, 4, false)?);
    let mut name_table: Option<(usize, usize)> = None;
    let mut maxp_table: Option<(usize, usize)> = None;
    for i in 0..num_tables {
        let rec = 12usize.saturating_add(i.saturating_mul(16));
        let Some(tag) = bytes.get(rec..rec + 4) else {
            break;
        };
        let off = usize::try_from(read_u32_e(bytes, rec + 8, false)?).ok()?;
        let len = usize::try_from(read_u32_e(bytes, rec + 12, false)?).ok()?;
        if tag == b"name" {
            name_table = Some((off, len));
        } else if tag == b"maxp" {
            maxp_table = Some((off, len));
        }
    }

    if let Some((off, len)) = name_table
        && let Some(tbl) = bytes.get(off..off.saturating_add(len))
        && tbl.len() >= 6
    {
        let count = usize::from(read_u16_e(tbl, 2, false).unwrap_or(0));
        let storage_off = usize::from(read_u16_e(tbl, 4, false).unwrap_or(0));
        let mut family_pref = None;
        let mut family = None;
        let mut style_pref = None;
        let mut style = None;
        let mut version = None;

        for i in 0..count {
            let rec = 6usize.saturating_add(i.saturating_mul(12));
            if rec + 12 > tbl.len() {
                break;
            }
            let platform_id = read_u16_e(tbl, rec, false).unwrap_or(0);
            let name_id = read_u16_e(tbl, rec + 6, false).unwrap_or(0);
            let s_len = usize::from(read_u16_e(tbl, rec + 8, false).unwrap_or(0));
            let s_off = usize::from(read_u16_e(tbl, rec + 10, false).unwrap_or(0));
            let start = storage_off.saturating_add(s_off);
            let Some(raw) = tbl.get(start..start.saturating_add(s_len)) else {
                continue;
            };
            if !matches!(name_id, 1 | 2 | 5 | 16 | 17) {
                continue;
            }
            if let Some(val) = decode_sfnt_name(raw, platform_id) {
                let target = match name_id {
                    16 => &mut family_pref,
                    1 => &mut family,
                    17 => &mut style_pref,
                    2 => &mut style,
                    5 => &mut version,
                    _ => continue,
                };
                if target.is_none() || platform_id == 3 {
                    *target = Some(val);
                }
            }
        }
        if let Some(v) = family_pref.or(family) {
            rows.push(("字体家族".to_owned(), v));
        }
        if let Some(v) = style_pref.or(style) {
            rows.push(("样式 / 字重".to_owned(), v));
        }
        if let Some(v) = version {
            rows.push(("版本".to_owned(), v));
        }
    }

    if let Some((off, len)) = maxp_table
        && len >= 6
        && let Some(num_glyphs) = read_u16_e(bytes, off + 4, false)
    {
        rows.push(("字形数".to_owned(), num_glyphs.to_string()));
    }

    Some(rows)
}

fn probe_font(path: &Path) -> Vec<PropertySection> {
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut buf = Vec::new();
    if file.take(2 * 1024 * 1024).read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    parse_sfnt_font(&buf)
        .and_then(|rows| PropertySection::new("字体信息", rows))
        .into_iter()
        .collect()
}

// ─── Linux .desktop entry ────────────────────────────────────────────────────

fn probe_desktop_entry(path: &Path) -> Vec<PropertySection> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut in_entry = false;
    let mut name_plain = None;
    let mut name_zh = None;
    let mut name_zh_cn = None;
    let mut exec = None;
    let mut categories = None;
    let mut mime_count = 0usize;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "Name" => name_plain = Some(val.to_owned()),
            "Name[zh]" => name_zh = Some(val.to_owned()),
            "Name[zh_CN]" | "Name[zh-CN]" => name_zh_cn = Some(val.to_owned()),
            "Exec" => exec = Some(val.to_owned()),
            "Categories" => categories = Some(val.trim_matches(';').replace(';', ", ")),
            "MimeType" => {
                mime_count += val.split(';').filter(|s| !s.trim().is_empty()).count();
            }
            _ => {}
        }
    }

    let mut rows = Vec::new();
    if let Some(n) = name_zh_cn.or(name_zh).or(name_plain) {
        rows.push(("应用名称".to_owned(), n));
    }
    if let Some(e) = exec {
        rows.push(("执行命令".to_owned(), e));
    }
    if let Some(c) = categories {
        rows.push(("分类".to_owned(), c));
    }
    if mime_count > 0 {
        rows.push(("支持的 MIME 类型".to_owned(), format!("{mime_count} 种")));
    }
    PropertySection::new("桌面快捷方式", rows)
        .into_iter()
        .collect()
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests should fail directly"
)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn parses_frame_rates_and_formats_media_numbers() {
        let fps = parse_rational_fps("24000/1001").expect("rational fps");
        assert!((fps - 23.976).abs() < 0.01);
        assert_eq!(format_fps(fps), "23.976 fps");
        assert_eq!(format_fps(60.0), "60 fps");
        assert_eq!(format_duration_secs(3725.0), "01:02:05");
        assert_eq!(format_duration_secs(95.0), "01:35");
        assert_eq!(format_bitrate_bps(12_500_000), "12.50 Mbps");
        assert_eq!(format_bitrate_bps(320_000), "320 kbps");
    }

    #[test]
    fn detects_text_encoding_and_eol() {
        let (enc, eol, lines, non_empty, chars) = inspect_text_bytes(b"hello\r\n\r\nworld\r\n");
        assert_eq!(enc, "ASCII");
        assert_eq!(eol, "CRLF (\\r\\n)");
        assert_eq!(lines, 3);
        assert_eq!(non_empty, 2);
        assert_eq!(chars, 16);

        let (enc_bom, eol_lf, _, _, _) = inspect_text_bytes(b"\xEF\xBB\xBF\xe4\xbd\xa0\xe5\xa5\xbd\n");
        assert_eq!(enc_bom, "UTF-8 (BOM)");
        assert_eq!(eol_lf, "LF (\\n)");
    }

    #[test]
    fn inspects_zip_archive_metadata() {
        let dir = std::env::temp_dir().join(format!(
            "arke-pilot-meta-zip-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let zip_path = dir.join("sample.zip");
        let file = std::fs::File::create(&zip_path).expect("create zip");
        let mut zw = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zw.add_directory("docs/", opts).expect("add dir");
        zw.start_file("docs/hello.txt", opts).expect("start file");
        zw.write_all(b"hello world hello world hello world")
            .expect("write");
        zw.finish().expect("finish");

        let sections = probe_zip_archive(&zip_path);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].title, "压缩包信息");
        assert!(sections[0].rows.iter().any(|(k, v)| k == "文件数" && v == "1"));
        assert!(sections[0].rows.iter().any(|(k, v)| k == "文件夹数" && v == "1"));
    }

    #[test]
    fn parses_minimal_elf_header() {
        let mut elf = vec![0u8; 64];
        elf[..4].copy_from_slice(b"\x7FELF");
        elf[4] = 2; // 64-bit
        elf[5] = 1; // little-endian
        elf[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
        elf[18..20].copy_from_slice(&0x3Eu16.to_le_bytes()); // x86_64
        let rows = parse_elf_info(&elf).expect("elf rows");
        assert!(rows.iter().any(|(k, v)| k == "格式" && v == "ELF 64-bit"));
        assert!(rows.iter().any(|(k, v)| k == "架构" && v == "x86_64"));
        assert!(rows.iter().any(|(k, v)| k == "链接方式" && v == "静态链接"));
    }

    #[test]
    fn parses_minimal_sfnt_font_header() {
        // Header (12) + 2 table records (32) + maxp (6) + name (6 + 12 + "MyFont")
        let font_name = b"MyFont";
        let name_storage_off = 6u16 + 12u16;
        let maxp_off = 44u32;
        let name_off = 50u32;
        let name_len = 18u32 + font_name.len() as u32;

        let mut data = Vec::new();
        data.extend_from_slice(b"\x00\x01\x00\x00"); // TTF
        data.extend_from_slice(&2u16.to_be_bytes()); // numTables
        data.extend_from_slice(&[0u8; 6]);
        // maxp record
        data.extend_from_slice(b"maxp");
        data.extend_from_slice(&0u32.to_be_bytes());
        data.extend_from_slice(&maxp_off.to_be_bytes());
        data.extend_from_slice(&6u32.to_be_bytes());
        // name record
        data.extend_from_slice(b"name");
        data.extend_from_slice(&0u32.to_be_bytes());
        data.extend_from_slice(&name_off.to_be_bytes());
        data.extend_from_slice(&name_len.to_be_bytes());
        // maxp table (version + numGlyphs)
        data.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        data.extend_from_slice(&42u16.to_be_bytes());
        // name table
        data.extend_from_slice(&0u16.to_be_bytes()); // format
        data.extend_from_slice(&1u16.to_be_bytes()); // count
        data.extend_from_slice(&name_storage_off.to_be_bytes());
        // NameRecord: platform 1 (Mac Roman), enc 0, lang 0, nameID 1 (family), len, off 0
        data.extend_from_slice(&1u16.to_be_bytes());
        data.extend_from_slice(&0u16.to_be_bytes());
        data.extend_from_slice(&0u16.to_be_bytes());
        data.extend_from_slice(&1u16.to_be_bytes());
        data.extend_from_slice(&(font_name.len() as u16).to_be_bytes());
        data.extend_from_slice(&0u16.to_be_bytes());
        data.extend_from_slice(font_name);

        let rows = parse_sfnt_font(&data).expect("sfnt rows");
        assert!(rows.iter().any(|(k, v)| k == "格式" && v == "TrueType (TTF)"));
        assert!(rows.iter().any(|(k, v)| k == "字体家族" && v == "MyFont"));
        assert!(rows.iter().any(|(k, v)| k == "字形数" && v == "42"));
    }
}
