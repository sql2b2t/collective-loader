//! Decoders run off the UI thread. A bounded queue provides backpressure while a
//! wallpaper is hidden. No clip is ever buffered in full or written to disk.
use super::*;
use image::{codecs::gif::GifDecoder, AnimationDecoder, ImageDecoder, ImageReader};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};

type Output = Result<Frame, String>;
pub(super) struct Frame {
    pub image: ColorImage,
    pub duration: Option<Duration>,
}

#[derive(Default)]
struct Process {
    child: Option<Child>,
    cancelled: bool,
}
impl Process {
    fn stop(&mut self) {
        self.cancelled = true;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub(super) struct Stream {
    pub rx: Receiver<Output>,
    process: Arc<Mutex<Process>>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        // Also interrupts a blocked read on malformed video input.
        self.process
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stop();
    }
}

impl Stream {
    pub fn start(path: PathBuf, ctx: egui::Context) -> Result<Self, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        let process = Arc::new(Mutex::new(Process::default()));
        let handle = process.clone();
        std::thread::Builder::new()
            .name("collective-wallpaper".to_owned())
            .spawn(move || {
                let emit = |frame| {
                    let sent = tx.send(Ok(frame)).is_ok();
                    if sent {
                        ctx.request_repaint();
                    }
                    sent
                };
                let result = decode(&path, &handle, emit);
                handle.lock().unwrap_or_else(|e| e.into_inner()).stop();
                if let Err(message) = result {
                    let _ = tx.send(Err(message));
                    ctx.request_repaint();
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { rx, process })
    }
}

fn error(e: impl std::fmt::Display) -> String {
    format!("Не удалось прочитать обои. {e}")
}

fn still_frame(img: image::DynamicImage, duration: Option<Duration>) -> Frame {
    let (width, height) = if duration.is_some() {
        (1280, 900)
    } else {
        (2560, 1800)
    };
    let img = if img.width() > width || img.height() > height {
        img.resize(width, height, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let img = img.into_rgba8();
    Frame {
        image: ColorImage::from_rgba_unmultiplied(
            [img.width() as usize, img.height() as usize],
            img.as_raw(),
        ),
        duration,
    }
}

fn limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(12_288);
    limits.max_image_height = Some(12_288);
    limits.max_alloc = Some(256 * 1024 * 1024);
    limits
}

fn decode(
    path: &Path,
    process: &Mutex<Process>,
    emit: impl Fn(Frame) -> bool,
) -> Result<(), String> {
    let ext = extension(path);
    let meta = std::fs::metadata(path).map_err(error)?;
    if !meta.is_file() || meta.len() == 0 {
        return Err("Выбери непустой файл с обоями.".into());
    }
    let demuxer = match ext.as_str() {
        "mp4" | "m4v" | "mov" => Some("mov"),
        "webm" | "mkv" => Some("matroska"),
        "avi" => Some("avi"),
        "png" | "jpg" | "jpeg" | "webp" | "gif" => None,
        _ => return Err("Выбери PNG, JPG, WebP, GIF или видео MP4, MOV, WebM, MKV, AVI.".into()),
    };
    if let Some(fmt) = demuxer {
        return video(path, fmt, process, emit);
    }
    if ext == "gif" {
        loop {
            let mut gif =
                GifDecoder::new(BufReader::new(File::open(path).map_err(error)?)).map_err(error)?;
            let (w, h) = gif.dimensions();
            if u64::from(w) * u64::from(h) > 16_777_216 {
                return Err("GIF слишком большой. Используй до 16 мегапикселей на кадр.".into());
            }
            gif.set_limits(limits()).map_err(error)?;
            let mut count = 0usize;
            for frame in gif.into_frames() {
                let frame = frame.map_err(error)?;
                let (num, den) = frame.delay().numer_denom_ms();
                let ms = if num == 0 {
                    100
                } else {
                    (num / den.max(1)).max(16)
                };
                let image = image::DynamicImage::ImageRgba8(frame.into_buffer());
                if !emit(still_frame(image, Some(Duration::from_millis(ms as u64)))) {
                    return Ok(());
                }
                count += 1;
            }
            if count == 0 {
                return Err("В GIF нет кадров.".into());
            }
            if count == 1 {
                return Ok(());
            }
        }
    }
    let mut reader = ImageReader::open(path)
        .map_err(error)?
        .with_guessed_format()
        .map_err(error)?;
    reader.limits(limits());
    let mut decoder = reader.into_decoder().map_err(error)?;
    if decoder.total_bytes() > 160 * 1024 * 1024 {
        return Err("Слишком большое изображение. Уменьши его разрешение.".into());
    }
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(error)?;
    image.apply_orientation(orientation);
    emit(still_frame(image, None));
    Ok(())
}

fn ffmpeg() -> PathBuf {
    let program = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    if let Some(path) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(program)))
        .filter(|path| path.is_file())
    {
        return path;
    }
    #[cfg(target_os = "macos")]
    for name in ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"] {
        if Path::new(name).is_file() {
            return name.into();
        }
    }
    program.into()
}

// PPM includes each frame's dimensions, avoiding an extra ffprobe process and
// allowing the source to change resolution without mixing up frame boundaries.
fn read_ppm(mut input: impl BufRead) -> Result<ColorImage, String> {
    let bad = "Не удалось декодировать видео. Проверь файл и поддержку кодека в FFmpeg.";
    let mut line = String::new();
    let mut next = || -> Result<String, String> {
        line.clear();
        (&mut input).take(64).read_line(&mut line).map_err(error)?;
        if !line.ends_with('\n') {
            return Err(bad.into());
        }
        Ok(line.trim().to_owned())
    };
    if next()? != "P6" {
        return Err(bad.into());
    }
    let size = next()?;
    let mut dims = size.split_whitespace().map(|s| s.parse::<usize>().ok());
    let (Some(Some(w @ 1..=1280)), Some(Some(h @ 1..=900)), None) =
        (dims.next(), dims.next(), dims.next())
    else {
        return Err(bad.into());
    };
    if next()? != "255" {
        return Err(bad.into());
    }
    let mut bytes = vec![0; w * h * 3];
    input.read_exact(&mut bytes).map_err(|_| bad.to_string())?;
    Ok(ColorImage::from_rgb([w, h], &bytes))
}

fn video(
    path: &Path,
    fmt: &str,
    process: &Mutex<Process>,
    emit: impl Fn(Frame) -> bool,
) -> Result<(), String> {
    let path = dunce::canonicalize(path).map_err(error)?;
    let mut command = Command::new(ffmpeg());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    const FILTER: &str =
        "fps=24,scale='min(iw,1280)':'min(ih,900)':force_original_aspect_ratio=decrease:flags=bilinear";
    let mut child = command
        .args(["-nostdin", "-hide_banner", "-loglevel", "error"])
        .args(["-threads", "2", "-filter_threads", "1", "-stream_loop", "-1"])
        .args(["-protocol_whitelist", "file", "-f", fmt, "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-vf", FILTER])
        .args(["-threads", "1", "-c:v", "ppm", "-pix_fmt", "rgb24"])
        .args(["-f", "image2pipe", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "Для видео нужен FFmpeg. Установи его в PATH или положи рядом с лоадером. PNG, JPG и GIF работают без него.".to_owned()
            } else {
                error(e)
            }
        })?;
    let mut input = BufReader::new(child.stdout.take().expect("piped stdout"));
    {
        let mut state = process.lock().unwrap_or_else(|e| e.into_inner());
        state.child = Some(child);
        if state.cancelled {
            state.stop();
            return Ok(());
        }
    }
    loop {
        let image = read_ppm(&mut input)?;
        if !emit(Frame {
            image,
            duration: Some(Duration::from_secs_f64(1. / 24.)),
        }) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ppm_stream_handles_frame_boundaries_and_errors() {
        let mut bytes = &b"P6\n2 1\n255\n\x00\x00\x00\xff\xff\xffP6\n1 1\n255\n\xff\x00\x00"[..];
        assert_eq!(read_ppm(&mut bytes).unwrap().size, [2, 1]);
        assert_eq!(read_ppm(&mut bytes).unwrap().pixels, [Color32::RED]);
        assert!(read_ppm(&mut bytes).is_err());
        assert!(read_ppm(&b"P6\n999999 999999\n255\n"[..]).is_err());
    }
    #[test]
    fn gif_stream_loops_with_per_frame_timing() {
        let path =
            std::env::temp_dir().join(format!("collective-{}.gif", launcher::unique_stamp()));
        let file = File::create(&path).unwrap();
        let mut encoder = image::codecs::gif::GifEncoder::new(file);
        for (c, ms) in [(255, 80), (0, 130)] {
            let rgba = image::RgbaImage::from_pixel(8, 8, image::Rgba([c, 0, 0, 255]));
            encoder
                .encode_frame(image::Frame::from_parts(
                    rgba,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(ms, 1),
                ))
                .unwrap();
        }
        drop(encoder);
        let stream = Stream::start(path.clone(), egui::Context::default()).unwrap();
        for (red, ms) in [(255, 80), (0, 130), (255, 80)] {
            let frame = stream
                .rx
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .unwrap();
            assert_eq!(frame.image.pixels[0].r(), red);
            assert_eq!(frame.duration, Some(Duration::from_millis(ms)));
        }
        drop(stream);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn built_in_images_decode_as_still_frames() {
        for name in ["bg2.jpg", "sakura-night.png"] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src-rs/ui/scene")
                .join(name);
            let stream = Stream::start(path, egui::Context::default()).unwrap();
            let frame = stream
                .rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            assert!(frame.image.size[0] > 0 && frame.image.size[1] > 0);
            assert!(frame.duration.is_none());
        }
    }

    #[test]
    fn corrupt_jpeg_reports_error() {
        let path =
            std::env::temp_dir().join(format!("collective-{}.jpg", launcher::unique_stamp()));
        std::fs::write(&path, b"not a jpeg").unwrap();
        let stream = Stream::start(path.clone(), egui::Context::default()).unwrap();
        let result = stream.rx.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(stream);
        std::fs::remove_file(path).unwrap();
        assert!(result.is_err());
    }
}
