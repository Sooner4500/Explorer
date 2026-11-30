use crate::folder::is_supported_video_path;
use crate::pano::{self, DetectedPano};
use eframe::egui::{Color32, ColorImage};
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::metadata::Orientation;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use jxl_oxide::{EnumColourEncoding, JxlImage, RenderingIntent};
use resvg::{tiny_skia, usvg};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

const MAX_CACHE_ITEMS: usize = 7;
const MAX_CACHE_BYTES: usize = 256 * 1024 * 1024;
const MIN_ANIMATION_DELAY: Duration = Duration::from_millis(20);
const MAX_SVG_RENDER_DIM: u32 = 4096;

#[derive(Debug, Clone)]
pub struct TimedFrame {
    pub image: ColorImage,
    pub delay: Duration,
}

/// Decoded visual media payload.
#[derive(Debug, Clone)]
pub enum MediaContent {
    Static(ColorImage),
    Animated {
        frames: Vec<TimedFrame>,
    },
    VideoPreview {
        thumbnail: Option<ColorImage>,
        note: Option<String>,
    },
}

impl MediaContent {
    pub fn first_frame(&self) -> Option<&ColorImage> {
        match self {
            Self::Static(img) => Some(img),
            Self::Animated { frames } => frames.first().map(|f| &f.image),
            Self::VideoPreview { thumbnail, .. } => thumbnail.as_ref(),
        }
    }

    #[cfg(test)]
    pub fn base_dimensions(&self) -> Option<[usize; 2]> {
        self.first_frame().map(|img| img.size)
    }

    pub fn frame_count(&self) -> usize {
        match self {
            Self::Static(_) => 1,
            Self::Animated { frames } => frames.len(),
            Self::VideoPreview { thumbnail, .. } => usize::from(thumbnail.is_some()),
        }
    }

    pub fn approx_bytes(&self) -> usize {
        match self {
            Self::Static(img) => img.pixels.len() * std::mem::size_of::<Color32>(),
            Self::Animated { frames } => frames
                .iter()
                .map(|f| f.image.pixels.len() * std::mem::size_of::<Color32>())
                .sum(),
            Self::VideoPreview { thumbnail, .. } => thumbnail
                .as_ref()
                .map_or(0, |img| img.pixels.len() * std::mem::size_of::<Color32>()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DecodedMedia {
    pub content: Arc<MediaContent>,
    pub format_label: String,
    pub svg_render_dim: Option<u32>,
    pub detected_pano: Option<DetectedPano>,
    pub is_video: bool,
}

pub fn rotate_color_image(src: &ColorImage, quarter_turns_cw: u8) -> ColorImage {
    let turns = quarter_turns_cw % 4;
    let [w, h] = src.size;
    if turns == 0 || w == 0 || h == 0 {
        return src.clone();
    }

    match turns {
        1 => {
            let new_w = h;
            let new_h = w;
            let mut pixels = vec![Color32::TRANSPARENT; new_w * new_h];
            for y in 0..h {
                for x in 0..w {
                    let new_x = h - 1 - y;
                    let new_y = x;
                    pixels[new_y * new_w + new_x] = src.pixels[y * w + x];
                }
            }
            ColorImage::new([new_w, new_h], pixels)
        }
        2 => {
            let pixels = src.pixels.iter().copied().rev().collect();
            ColorImage::new([w, h], pixels)
        }
        3 => {
            let new_w = h;
            let new_h = w;
            let mut pixels = vec![Color32::TRANSPARENT; new_w * new_h];
            for y in 0..h {
                for x in 0..w {
                    let new_x = y;
                    let new_y = w - 1 - x;
                    pixels[new_y * new_w + new_x] = src.pixels[y * w + x];
                }
            }
            ColorImage::new([new_w, new_h], pixels)
        }
        _ => unreachable!(),
    }
}

fn shared_fontdb() -> &'static Arc<usvg::fontdb::Database> {
    static FONT_DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONT_DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    })
}

fn is_svg_payload(bytes: &[u8], path_hint: Option<&Path>) -> bool {
    if let Some(ext) = path_hint
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
    {
        let ext_lower = ext.to_ascii_lowercase();
        if ext_lower == "svg" || ext_lower == "svgz" {
            return true;
        }
    }

    let head = &bytes[..bytes.len().min(1024)];
    if let Ok(text) = std::str::from_utf8(head) {
        let trimmed = text.trim_start_matches('\u{feff}').trim_start();
        return trimmed.starts_with("<svg")
            || (trimmed.starts_with("<?xml") && text.contains("<svg"));
    }
    false
}

fn is_jxl_payload(bytes: &[u8], path_hint: Option<&Path>) -> bool {
    if let Some(ext) = path_hint
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        && ext.eq_ignore_ascii_case("jxl")
    {
        return true;
    }
    bytes.starts_with(&[0xFF, 0x0A])
        || (bytes.len() >= 12 && &bytes[..12] == b"\x00\x00\x00\x0CJXL \x0D\x0A\x87\x0A")
}

fn decode_svg(
    bytes: &[u8],
    path_hint: Option<&Path>,
    target_max_dim: u32,
) -> Result<DecodedMedia, String> {
    let mut opt = usvg::Options {
        resources_dir: path_hint.and_then(|p| p.parent().map(Path::to_path_buf)),
        fontdb: Arc::clone(shared_fontdb()),
        ..usvg::Options::default()
    };
    let _ = &mut opt;

    let tree = usvg::Tree::from_data(bytes, &opt).map_err(|e| format!("SVG parse error: {e}"))?;
    let size = tree.size();
    let src_w = size.width().max(1.0);
    let src_h = size.height().max(1.0);

    let clamped_target = target_max_dim.clamp(128, MAX_SVG_RENDER_DIM) as f32;
    let scale = clamped_target / src_w.max(src_h);
    let pixel_w = (src_w * scale)
        .round()
        .clamp(1.0, MAX_SVG_RENDER_DIM as f32) as u32;
    let pixel_h = (src_h * scale)
        .round()
        .clamp(1.0, MAX_SVG_RENDER_DIM as f32) as u32;

    let mut pixmap = tiny_skia::Pixmap::new(pixel_w, pixel_h)
        .ok_or_else(|| "Failed to allocate SVG pixmap".to_owned())?;
    let transform =
        tiny_skia::Transform::from_scale(pixel_w as f32 / src_w, pixel_h as f32 / src_h);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    let color_image =
        ColorImage::from_rgba_premultiplied([pixel_w as usize, pixel_h as usize], pixmap.data());
    Ok(DecodedMedia {
        content: Arc::new(MediaContent::Static(color_image)),
        format_label: "SVG".to_owned(),
        svg_render_dim: Some(pixel_w.max(pixel_h)),
        detected_pano: None,
        is_video: false,
    })
}

fn jxl_framebuffer_to_color_image(fb: &jxl_oxide::FrameBuffer) -> ColorImage {
    let w = fb.width();
    let h = fb.height();
    let channels = fb.channels();
    let buf = fb.buf();
    let mut rgba = Vec::with_capacity(w * h * 4);

    let to_u8 = |v: f32| -> u8 { (v.clamp(0.0, 1.0) * 255.0).round() as u8 };

    for px in buf.chunks_exact(channels) {
        match channels {
            1 => {
                let g = to_u8(px[0]);
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
            2 => {
                let g = to_u8(px[0]);
                let a = to_u8(px[1]);
                rgba.extend_from_slice(&[g, g, g, a]);
            }
            3 => {
                rgba.extend_from_slice(&[to_u8(px[0]), to_u8(px[1]), to_u8(px[2]), 255]);
            }
            _ => {
                rgba.extend_from_slice(&[to_u8(px[0]), to_u8(px[1]), to_u8(px[2]), to_u8(px[3])]);
            }
        }
    }

    ColorImage::from_rgba_unmultiplied([w, h], &rgba)
}

fn decode_jxl(bytes: &[u8], path_hint: Option<&Path>) -> Result<DecodedMedia, String> {
    let mut jxl = JxlImage::builder()
        .read(Cursor::new(bytes))
        .map_err(|e| format!("JPEG XL decode error: {e}"))?;
    jxl.request_color_encoding(EnumColourEncoding::srgb(RenderingIntent::Perceptual));

    let frame_count = jxl.num_loaded_keyframes();
    if frame_count == 0 {
        return Err("JPEG XL image contains no keyframes".to_owned());
    }

    if frame_count > 1 && jxl.image_header().metadata.animation.is_some() {
        let anim = jxl.image_header().metadata.animation.as_ref().unwrap();
        let tps_num = anim.tps_numerator.max(1) as f64;
        let tps_den = anim.tps_denominator.max(1) as f64;
        let mut frames = Vec::with_capacity(frame_count);
        for idx in 0..frame_count {
            let render = jxl
                .render_frame(idx)
                .map_err(|e| format!("JPEG XL frame {idx} error: {e}"))?;
            let fb = render.image_all_channels();
            let image = jxl_framebuffer_to_color_image(&fb);
            let secs = (render.duration() as f64) * tps_den / tps_num;
            let delay = Duration::from_secs_f64(secs.max(0.0)).max(MIN_ANIMATION_DELAY);
            frames.push(TimedFrame { image, delay });
        }
        return Ok(DecodedMedia {
            content: Arc::new(MediaContent::Animated { frames }),
            format_label: "JPEG XL (Animated)".to_owned(),
            svg_render_dim: None,
            detected_pano: None,
            is_video: false,
        });
    }

    let render = jxl
        .render_frame(0)
        .map_err(|e| format!("JPEG XL render error: {e}"))?;
    let fb = render.image_all_channels();
    let image = jxl_framebuffer_to_color_image(&fb);
    let detected_pano = pano::detect_pano(bytes, path_hint, &image);
    Ok(DecodedMedia {
        content: Arc::new(MediaContent::Static(image)),
        format_label: "JPEG XL".to_owned(),
        svg_render_dim: None,
        detected_pano,
        is_video: false,
    })
}

fn exif_orientation_fallback(bytes: &[u8]) -> Option<Orientation> {
    let mut cursor = Cursor::new(bytes);
    let exif = exif::Reader::new().read_from_container(&mut cursor).ok()?;
    let field = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?;
    let val = field.value.get_uint(0)?;
    u8::try_from(val).ok().and_then(Orientation::from_exif)
}

fn dynamic_image_to_color_image(img: DynamicImage, orientation: Orientation) -> ColorImage {
    let mut img = img;
    img.apply_orientation(orientation);
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw())
}

fn collect_animation_frames<'a, D: AnimationDecoder<'a>>(
    decoder: D,
    orientation: Orientation,
) -> Result<Vec<TimedFrame>, String> {
    let frames = decoder
        .into_frames()
        .collect_frames()
        .map_err(|e| format!("Animation decode error: {e}"))?;
    let mut out = Vec::with_capacity(frames.len());
    for frame in frames {
        let delay = Duration::from(frame.delay()).max(MIN_ANIMATION_DELAY);
        let dyn_img = DynamicImage::ImageRgba8(frame.into_buffer());
        let image = dynamic_image_to_color_image(dyn_img, orientation);
        out.push(TimedFrame { image, delay });
    }
    Ok(out)
}

fn format_display_name(format: ImageFormat, animated: bool) -> String {
    let base = match format {
        ImageFormat::Png => {
            if animated {
                "APNG"
            } else {
                "PNG"
            }
        }
        ImageFormat::Jpeg => "JPEG",
        ImageFormat::Gif => "GIF",
        ImageFormat::WebP => "WebP",
        ImageFormat::Bmp => "BMP",
        ImageFormat::Ico => "ICO",
        ImageFormat::Tiff => "TIFF",
        ImageFormat::Tga => "TGA",
        ImageFormat::Pnm => "PNM",
        ImageFormat::Qoi => "QOI",
        ImageFormat::Hdr => "HDR",
        ImageFormat::OpenExr => "OpenEXR",
        ImageFormat::Farbfeld => "Farbfeld",
        ImageFormat::Dds => "DDS",
        _ => "Image",
    };
    if animated && format != ImageFormat::Png {
        format!("{base} (Animated)")
    } else {
        base.to_owned()
    }
}

pub fn decode_bytes(
    bytes: &[u8],
    path_hint: Option<&Path>,
    svg_max_dim: u32,
) -> Result<DecodedMedia, String> {
    if is_svg_payload(bytes, path_hint) {
        return decode_svg(bytes, path_hint, svg_max_dim);
    }
    if is_jxl_payload(bytes, path_hint) {
        return decode_jxl(bytes, path_hint);
    }

    let guessed_format = image::guess_format(bytes)
        .ok()
        .or_else(|| path_hint.and_then(|p| ImageFormat::from_path(p).ok()));

    if let Some(fmt) = guessed_format {
        match fmt {
            ImageFormat::Gif => {
                let decoder = GifDecoder::new(Cursor::new(bytes))
                    .map_err(|e| format!("GIF decode error: {e}"))?;
                let frames = collect_animation_frames(decoder, Orientation::NoTransforms)?;
                if frames.len() > 1 {
                    return Ok(DecodedMedia {
                        content: Arc::new(MediaContent::Animated { frames }),
                        format_label: format_display_name(ImageFormat::Gif, true),
                        svg_render_dim: None,
                        detected_pano: None,
                        is_video: false,
                    });
                } else if let Some(first) = frames.into_iter().next() {
                    let detected_pano = pano::detect_pano(bytes, path_hint, &first.image);
                    return Ok(DecodedMedia {
                        content: Arc::new(MediaContent::Static(first.image)),
                        format_label: format_display_name(ImageFormat::Gif, false),
                        svg_render_dim: None,
                        detected_pano,
                        is_video: false,
                    });
                }
            }
            ImageFormat::WebP => {
                let mut decoder = WebPDecoder::new(Cursor::new(bytes))
                    .map_err(|e| format!("WebP decode error: {e}"))?;
                let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
                let orientation = if orientation == Orientation::NoTransforms {
                    exif_orientation_fallback(bytes).unwrap_or(orientation)
                } else {
                    orientation
                };
                if decoder.has_animation() {
                    let frames = collect_animation_frames(decoder, orientation)?;
                    if frames.len() > 1 {
                        return Ok(DecodedMedia {
                            content: Arc::new(MediaContent::Animated { frames }),
                            format_label: format_display_name(ImageFormat::WebP, true),
                            svg_render_dim: None,
                            detected_pano: None,
                            is_video: false,
                        });
                    } else if let Some(first) = frames.into_iter().next() {
                        let detected_pano = pano::detect_pano(bytes, path_hint, &first.image);
                        return Ok(DecodedMedia {
                            content: Arc::new(MediaContent::Static(first.image)),
                            format_label: format_display_name(ImageFormat::WebP, false),
                            svg_render_dim: None,
                            detected_pano,
                            is_video: false,
                        });
                    }
                } else {
                    let dyn_img = DynamicImage::from_decoder(decoder)
                        .map_err(|e| format!("WebP decode error: {e}"))?;
                    let color_image = dynamic_image_to_color_image(dyn_img, orientation);
                    let detected_pano = pano::detect_pano(bytes, path_hint, &color_image);
                    return Ok(DecodedMedia {
                        content: Arc::new(MediaContent::Static(color_image)),
                        format_label: format_display_name(ImageFormat::WebP, false),
                        svg_render_dim: None,
                        detected_pano,
                        is_video: false,
                    });
                }
            }
            ImageFormat::Png => {
                let mut decoder = PngDecoder::new(Cursor::new(bytes))
                    .map_err(|e| format!("PNG decode error: {e}"))?;
                let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
                let orientation = if orientation == Orientation::NoTransforms {
                    exif_orientation_fallback(bytes).unwrap_or(orientation)
                } else {
                    orientation
                };
                if decoder.is_apng().unwrap_or(false) {
                    let apng = decoder
                        .apng()
                        .map_err(|e| format!("APNG decode error: {e}"))?;
                    let frames = collect_animation_frames(apng, orientation)?;
                    if frames.len() > 1 {
                        return Ok(DecodedMedia {
                            content: Arc::new(MediaContent::Animated { frames }),
                            format_label: format_display_name(ImageFormat::Png, true),
                            svg_render_dim: None,
                            detected_pano: None,
                            is_video: false,
                        });
                    } else if let Some(first) = frames.into_iter().next() {
                        let detected_pano = pano::detect_pano(bytes, path_hint, &first.image);
                        return Ok(DecodedMedia {
                            content: Arc::new(MediaContent::Static(first.image)),
                            format_label: format_display_name(ImageFormat::Png, false),
                            svg_render_dim: None,
                            detected_pano,
                            is_video: false,
                        });
                    }
                } else {
                    let dyn_img = DynamicImage::from_decoder(decoder)
                        .map_err(|e| format!("PNG decode error: {e}"))?;
                    let color_image = dynamic_image_to_color_image(dyn_img, orientation);
                    let detected_pano = pano::detect_pano(bytes, path_hint, &color_image);
                    return Ok(DecodedMedia {
                        content: Arc::new(MediaContent::Static(color_image)),
                        format_label: format_display_name(ImageFormat::Png, false),
                        svg_render_dim: None,
                        detected_pano,
                        is_video: false,
                    });
                }
            }
            _ => {}
        }
    }

    let mut reader = ImageReader::new(Cursor::new(bytes));
    if let Some(fmt) = guessed_format {
        reader.set_format(fmt);
    } else {
        reader = reader
            .with_guessed_format()
            .map_err(|e| format!("Failed to sniff image format: {e}"))?;
    }

    let detected = reader.format();
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| format!("Unsupported or invalid image: {e}"))?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let orientation = if orientation == Orientation::NoTransforms {
        exif_orientation_fallback(bytes).unwrap_or(orientation)
    } else {
        orientation
    };
    let dyn_img =
        DynamicImage::from_decoder(decoder).map_err(|e| format!("Image decode error: {e}"))?;
    let color_image = dynamic_image_to_color_image(dyn_img, orientation);
    let is_insp = path_hint
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("insp"));
    let label = if is_insp {
        "INSP (JPEG)".to_owned()
    } else {
        detected
            .map(|f| format_display_name(f, false))
            .unwrap_or_else(|| "Image".to_owned())
    };
    let detected_pano = pano::detect_pano(bytes, path_hint, &color_image);

    Ok(DecodedMedia {
        content: Arc::new(MediaContent::Static(color_image)),
        format_label: label,
        svg_render_dim: None,
        detected_pano,
        is_video: false,
    })
}

enum FfmpegFrameResult {
    Frame(Vec<u8>),
    EmptyOrFailed,
    NotInstalled,
}

fn extract_video_frame_png(path: &Path, seek_seconds: &str) -> FfmpegFrameResult {
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-ss",
        seek_seconds,
        "-i",
    ])
    .arg(path)
    .args(["-frames:v", "1", "-f", "image2pipe", "-vcodec", "png", "-"])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    match cmd.output() {
        Ok(out) => {
            if out.status.success() && !out.stdout.is_empty() {
                FfmpegFrameResult::Frame(out.stdout)
            } else {
                FfmpegFrameResult::EmptyOrFailed
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => FfmpegFrameResult::NotInstalled,
        Err(_) => FfmpegFrameResult::EmptyOrFailed,
    }
}

pub fn decode_video_preview(path: &Path) -> DecodedMedia {
    let ext_label = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_uppercase())
        .unwrap_or_else(|| "VIDEO".to_owned());

    let (attempt_label, png_bytes) = match extract_video_frame_png(path, "10") {
        FfmpegFrameResult::Frame(bytes) => ("10s preview", Some(bytes)),
        FfmpegFrameResult::EmptyOrFailed => match extract_video_frame_png(path, "0") {
            FfmpegFrameResult::Frame(bytes) => ("0s preview", Some(bytes)),
            FfmpegFrameResult::EmptyOrFailed => {
                return DecodedMedia {
                    content: Arc::new(MediaContent::VideoPreview {
                        thumbnail: None,
                        note: Some(
                            "Could not extract preview frame — press V to launch video".to_owned(),
                        ),
                    }),
                    format_label: format!("{ext_label} Video"),
                    svg_render_dim: None,
                    detected_pano: None,
                    is_video: true,
                };
            }
            FfmpegFrameResult::NotInstalled => {
                return DecodedMedia {
                    content: Arc::new(MediaContent::VideoPreview {
                        thumbnail: None,
                        note: Some(
                            "Install ffmpeg to preview video stills — press V to launch video"
                                .to_owned(),
                        ),
                    }),
                    format_label: format!("{ext_label} Video"),
                    svg_render_dim: None,
                    detected_pano: None,
                    is_video: true,
                };
            }
        },
        FfmpegFrameResult::NotInstalled => {
            return DecodedMedia {
                content: Arc::new(MediaContent::VideoPreview {
                    thumbnail: None,
                    note: Some(
                        "Install ffmpeg to preview video stills — press V to launch video"
                            .to_owned(),
                    ),
                }),
                format_label: format!("{ext_label} Video"),
                svg_render_dim: None,
                detected_pano: None,
                is_video: true,
            };
        }
    };

    if let Some(bytes) = png_bytes
        && let Ok(decoded) = decode_bytes(&bytes, None, 1024)
        && let Some(frame) = decoded.content.first_frame().cloned()
    {
        let detected_pano = pano::detect_pano(&[], None, &frame);
        return DecodedMedia {
            content: Arc::new(MediaContent::VideoPreview {
                thumbnail: Some(frame),
                note: None,
            }),
            format_label: format!("{ext_label} Video ({attempt_label})"),
            svg_render_dim: None,
            detected_pano,
            is_video: true,
        };
    }

    DecodedMedia {
        content: Arc::new(MediaContent::VideoPreview {
            thumbnail: None,
            note: Some("Could not decode preview frame — press V to launch video".to_owned()),
        }),
        format_label: format!("{ext_label} Video"),
        svg_render_dim: None,
        detected_pano: None,
        is_video: true,
    }
}

pub fn decode_file(path: &Path, svg_max_dim: u32) -> Result<DecodedMedia, String> {
    if is_supported_video_path(path) {
        return Ok(decode_video_preview(path));
    }
    let bytes = fs::read(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    decode_bytes(&bytes, Some(path), svg_max_dim)
}

#[derive(Debug, Clone)]
struct DecodeJob {
    generation: u64,
    path: PathBuf,
    svg_max_dim: u32,
    is_active: bool,
}

#[derive(Debug, Clone)]
pub struct DecodeResultMsg {
    pub generation: u64,
    pub path: PathBuf,
    pub is_active: bool,
    pub result: Result<DecodedMedia, String>,
}

pub struct DecodeManager {
    tx: Sender<DecodeJob>,
    rx: Receiver<DecodeResultMsg>,
    cache: HashMap<PathBuf, DecodedMedia>,
    lru_order: VecDeque<PathBuf>,
    current_generation: u64,
}

impl DecodeManager {
    pub fn new(repaint_ctx: eframe::egui::Context) -> Self {
        let (job_tx, job_rx) = mpsc::channel::<DecodeJob>();
        let (res_tx, res_rx) = mpsc::channel::<DecodeResultMsg>();

        thread::Builder::new()
            .name("viewalpha-decoder".to_owned())
            .spawn(move || {
                while let Ok(first) = job_rx.recv() {
                    let mut pending = vec![first];
                    while let Ok(more) = job_rx.try_recv() {
                        pending.push(more);
                    }
                    let latest_gen = pending.iter().map(|j| j.generation).max().unwrap_or(0);
                    // Only process the most recent navigation generation so rapid key holds skip stale work.
                    let mut batch: Vec<DecodeJob> = pending
                        .into_iter()
                        .filter(|j| j.generation == latest_gen)
                        .collect();
                    // Process active image before adjacent preloads.
                    batch.sort_by_key(|j| !j.is_active);

                    for job in batch {
                        let result = decode_file(&job.path, job.svg_max_dim);
                        if res_tx
                            .send(DecodeResultMsg {
                                generation: job.generation,
                                path: job.path,
                                is_active: job.is_active,
                                result,
                            })
                            .is_err()
                        {
                            return;
                        }
                        repaint_ctx.request_repaint();
                    }
                }
            })
            .expect("failed to spawn decoder worker thread");

        Self {
            tx: job_tx,
            rx: res_rx,
            cache: HashMap::new(),
            lru_order: VecDeque::new(),
            current_generation: 0,
        }
    }

    pub fn get_cached(&mut self, path: &Path, required_svg_dim: u32) -> Option<DecodedMedia> {
        let cached = self.cache.get(path)?.clone();
        if let Some(rendered_dim) = cached.svg_render_dim
            && rendered_dim + 128 < required_svg_dim
            && rendered_dim < MAX_SVG_RENDER_DIM
        {
            return None;
        }
        self.touch_lru(path);
        Some(cached)
    }

    pub fn request(&mut self, active_path: &Path, neighbors: &[PathBuf], svg_max_dim: u32) -> u64 {
        self.current_generation += 1;
        let generation = self.current_generation;

        if self.get_cached(active_path, svg_max_dim).is_none() {
            let _ = self.tx.send(DecodeJob {
                generation,
                path: active_path.to_path_buf(),
                svg_max_dim,
                is_active: true,
            });
        }

        for neighbor in neighbors {
            if neighbor != active_path && self.get_cached(neighbor, svg_max_dim).is_none() {
                let _ = self.tx.send(DecodeJob {
                    generation,
                    path: neighbor.clone(),
                    svg_max_dim,
                    is_active: false,
                });
            }
        }

        generation
    }

    pub fn poll_results(&mut self) -> Vec<DecodeResultMsg> {
        let mut ready = Vec::new();
        while let Ok(msg) = self.rx.try_recv() {
            if let Ok(ref decoded) = msg.result {
                self.insert_cache(msg.path.clone(), decoded.clone());
            }
            ready.push(msg);
        }
        ready
    }

    pub fn current_generation(&self) -> u64 {
        self.current_generation
    }

    fn touch_lru(&mut self, path: &Path) {
        self.lru_order.retain(|p| p != path);
        self.lru_order.push_back(path.to_path_buf());
    }

    fn insert_cache(&mut self, path: PathBuf, media: DecodedMedia) {
        self.cache.insert(path.clone(), media);
        self.touch_lru(&path);

        while self.lru_order.len() > MAX_CACHE_ITEMS || self.total_cache_bytes() > MAX_CACHE_BYTES {
            if self.lru_order.len() <= 1 {
                break;
            }
            if let Some(oldest) = self.lru_order.pop_front() {
                self.cache.remove(&oldest);
            }
        }
    }

    fn total_cache_bytes(&self) -> usize {
        self.cache.values().map(|m| m.content.approx_bytes()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn rotates_non_square_color_image_all_four_orientations() {
        // 2x3 image:
        // [A, B]
        // [C, D]
        // [E, F]
        let a = Color32::from_rgb(1, 0, 0);
        let b = Color32::from_rgb(2, 0, 0);
        let c = Color32::from_rgb(3, 0, 0);
        let d = Color32::from_rgb(4, 0, 0);
        let e = Color32::from_rgb(5, 0, 0);
        let f = Color32::from_rgb(6, 0, 0);
        let img = ColorImage::new([2, 3], vec![a, b, c, d, e, f]);

        let r90 = rotate_color_image(&img, 1);
        assert_eq!(r90.size, [3, 2]);
        assert_eq!(r90.pixels, vec![e, c, a, f, d, b]);

        let r180 = rotate_color_image(&img, 2);
        assert_eq!(r180.size, [2, 3]);
        assert_eq!(r180.pixels, vec![f, e, d, c, b, a]);

        let r270 = rotate_color_image(&img, 3);
        assert_eq!(r270.size, [3, 2]);
        assert_eq!(r270.pixels, vec![b, d, f, a, c, e]);

        let r360 = rotate_color_image(&r270, 1);
        assert_eq!(r360, img);
    }

    #[test]
    fn decodes_png_jpeg_insp_svg_and_animated_gif() {
        // PNG
        let mut rgba = RgbaImage::new(4, 2);
        rgba.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        let mut png_bytes = Vec::new();
        DynamicImage::ImageRgba8(rgba.clone())
            .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
            .unwrap();
        let decoded_png = decode_bytes(&png_bytes, Some(Path::new("test.png")), 1024).unwrap();
        assert_eq!(decoded_png.content.base_dimensions(), Some([4, 2]));
        assert_eq!(decoded_png.format_label, "PNG");

        // JPEG
        let mut jpg_bytes = Vec::new();
        DynamicImage::ImageRgba8(rgba)
            .to_rgb8()
            .write_to(&mut Cursor::new(&mut jpg_bytes), ImageFormat::Jpeg)
            .unwrap();
        let decoded_jpg = decode_bytes(&jpg_bytes, Some(Path::new("test.jpg")), 1024).unwrap();
        assert_eq!(decoded_jpg.content.base_dimensions(), Some([4, 2]));
        assert_eq!(decoded_jpg.format_label, "JPEG");

        // .insp (JPEG payload + trailing Insta360 binary trailer)
        let mut insp_bytes = jpg_bytes;
        insp_bytes.extend_from_slice(b"8db42d694ccc418790edff439fe026bf");
        let decoded_insp = decode_bytes(&insp_bytes, Some(Path::new("raw.insp")), 1024).unwrap();
        assert_eq!(decoded_insp.format_label, "INSP (JPEG)");
        assert_eq!(
            decoded_insp.detected_pano,
            Some(DetectedPano {
                kind: pano::PanoKind::DualFisheye,
                confident: true,
            })
        );

        // SVG
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="red"/></svg>"#;
        let decoded_svg = decode_bytes(svg, Some(Path::new("icon.svg")), 800).unwrap();
        assert_eq!(decoded_svg.content.base_dimensions(), Some([800, 400]));
        assert_eq!(decoded_svg.format_label, "SVG");

        // Animated GIF (2 frames)
        let mut gif_bytes = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut gif_bytes);
            let f1 = image::Frame::from_parts(
                RgbaImage::from_pixel(2, 2, Rgba([255, 0, 0, 255])),
                0,
                0,
                image::Delay::from_numer_denom_ms(50, 1),
            );
            let f2 = image::Frame::from_parts(
                RgbaImage::from_pixel(2, 2, Rgba([0, 255, 0, 255])),
                0,
                0,
                image::Delay::from_numer_denom_ms(80, 1),
            );
            enc.encode_frames([f1, f2]).unwrap();
        }
        let decoded_gif = decode_bytes(&gif_bytes, Some(Path::new("anim.gif")), 1024).unwrap();
        assert_eq!(decoded_gif.content.frame_count(), 2);
        assert_eq!(decoded_gif.format_label, "GIF (Animated)");

        // Verify PNG encoder availability directly as sanity check
        let _ = image::codecs::png::PngEncoder::new(Vec::new());
    }

    #[test]
    fn decodes_minimal_jxl_codestream() {
        // Minimal valid 8x8 JXL codestream header+frame taken from jxl-oxide doctests
        let jxl_bytes: &[u8] = &[
            0xff, 0x0a, 0x30, 0x54, 0x10, 0x09, 0x08, 0x06, 0x01, 0x00, 0x78, 0x00, 0x4b, 0x38,
            0x41, 0x3c, 0xb6, 0x3a, 0x51, 0xfe, 0x00, 0x47, 0x1e, 0xa0, 0x85, 0xb8, 0x27, 0x1a,
            0x48, 0x45, 0x84, 0x1b, 0x71, 0x4f, 0xa8, 0x3e, 0x8e, 0x30, 0x03, 0x92, 0x84, 0x01,
        ];
        let decoded = decode_bytes(jxl_bytes, Some(Path::new("sample.jxl")), 1024).unwrap();
        assert_eq!(decoded.format_label, "JPEG XL");
        let dims = decoded.content.base_dimensions().unwrap();
        assert!(dims[0] > 0);
        assert!(dims[1] > 0);
    }

    #[test]
    fn video_decode_falls_back_gracefully_without_crashing() {
        let decoded = decode_file(Path::new("/tmp/nonexistent_video_sample.mp4"), 1024).unwrap();
        assert!(decoded.is_video);
        assert_eq!(decoded.format_label, "MP4 Video");
        assert!(decoded.content.first_frame().is_none());
    }
}
