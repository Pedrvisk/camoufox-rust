//! Record screencast frames to a video file.
//!
//! [`crate::page::JugglerPage::record_video`] starts the page's screencast
//! and writes every frame to disk until [`VideoRecording::stop`]:
//!
//! ```no_run
//! # async fn demo(page: &camoufox_juggler::JugglerPage) -> camoufox_juggler::Result<()> {
//! use camoufox_juggler::VideoOptions;
//!
//! let recording = page.record_video("run.avi", VideoOptions::default()).await?;
//! page.goto("https://example.com").await?;
//! let video = recording.stop().await?;
//! println!("{} frames, {:?}", video.frames, video.duration);
//! # Ok(())
//! # }
//! ```
//!
//! - A path ending in `.avi` is written by the crate itself as Motion-JPEG
//!   AVI (no extra tools; plays in VLC, mpv, ffmpeg and browsers that
//!   support MJPEG).
//! - Any other extension (`.mp4`, `.webm`, `.mkv`, `.gif`, ...) pipes the
//!   frames through `ffmpeg`, which must be on `PATH` (or set
//!   [`VideoOptions::ffmpeg`]).
//!
//! The browser only sends a frame when the page changes, so frames are
//! placed by their timestamps: a still page repeats the last frame, and the
//! video plays back in real time at [`VideoOptions::fps`].
//!
//! [`VideoWriter`] is the encoder on its own, for frames you collect
//! yourself from [`crate::page::JugglerPage::screencast_frames`].

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use crate::error::{JugglerError, Result};
use crate::screencast::ScreencastFrame;

/// Options for [`crate::page::JugglerPage::record_video`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoOptions {
    /// Output frame rate (default 10).
    pub fps: u32,
    /// Maximum frame width; the browser scales the viewport to fit
    /// (default 1280).
    pub width: u64,
    /// Maximum frame height (default 720).
    pub height: u64,
    /// JPEG quality of each frame, 0-100 (default 80).
    pub quality: u64,
    /// `ffmpeg` binary for formats other than `.avi` (default `ffmpeg`).
    pub ffmpeg: PathBuf,
}

impl Default for VideoOptions {
    fn default() -> Self {
        Self {
            fps: 10,
            width: 1280,
            height: 720,
            quality: 80,
            ffmpeg: PathBuf::from("ffmpeg"),
        }
    }
}

impl VideoOptions {
    /// Sets the frame rate (builder style).
    pub fn with_fps(mut self, fps: u32) -> Self {
        self.fps = fps;
        self
    }

    /// Sets the maximum frame size (builder style).
    pub fn with_size(mut self, width: u64, height: u64) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// Sets the JPEG quality (builder style).
    pub fn with_quality(mut self, quality: u64) -> Self {
        self.quality = quality;
        self
    }

    /// Sets the `ffmpeg` binary (builder style).
    pub fn with_ffmpeg(mut self, ffmpeg: impl Into<PathBuf>) -> Self {
        self.ffmpeg = ffmpeg.into();
        self
    }
}

/// What a finished recording produced.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoSummary {
    /// The video file.
    pub path: PathBuf,
    /// Frames in the video (captured frames plus repeats).
    pub frames: u64,
    /// Frames the browser sent. Can be more than `frames` when the
    /// browser sends frames faster than the frame rate (the last frame of
    /// each slot wins).
    pub captured: u64,
    /// Video length.
    pub duration: Duration,
    /// Width of the first frame in pixels (0 when nothing was captured).
    pub width: u32,
    /// Height of the first frame in pixels.
    pub height: u32,
}

/// Encodes screencast frames into a video file at a fixed frame rate.
///
/// Frames are placed by their [`ScreencastFrame::timestamp`] (or by when
/// they arrive, when it is 0); gaps repeat the previous frame and frames
/// faster than the frame rate replace each other. Call [`VideoWriter::finish`] to close the file.
pub struct VideoWriter {
    sink: Option<Sink>,
    path: PathBuf,
    fps: u32,
    first_timestamp: Option<f64>,
    started: Option<Instant>,
    pending: Option<Vec<u8>>,
    written: u64,
    captured: u64,
    width: u32,
    height: u32,
}

enum Sink {
    Avi(AviWriter),
    Ffmpeg {
        child: Child,
        stdin: Option<ChildStdin>,
    },
}

impl VideoWriter {
    /// Creates the output file. `.avi` is written natively; other
    /// extensions go through `ffmpeg` (see [`VideoOptions::ffmpeg`]).
    pub fn create(path: impl AsRef<Path>, options: &VideoOptions) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        if options.fps == 0 {
            return Err(JugglerError::Protocol(
                "video fps must be at least 1".into(),
            ));
        }
        let is_avi = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("avi"));
        let sink = if is_avi {
            Sink::Avi(AviWriter::create(&path, options.fps)?)
        } else {
            let mut child = ffmpeg_command(&options.ffmpeg, options.fps, &path)
                .spawn()
                .map_err(|e| {
                    JugglerError::Io(format!(
                        "start {} (needed for .{} video; use .avi to skip it): {e}",
                        options.ffmpeg.display(),
                        path.extension().and_then(|e| e.to_str()).unwrap_or("")
                    ))
                })?;
            let stdin = child.stdin.take();
            Sink::Ffmpeg { child, stdin }
        };
        Ok(Self {
            sink: Some(sink),
            path,
            fps: options.fps,
            first_timestamp: None,
            started: None,
            pending: None,
            written: 0,
            captured: 0,
            width: 0,
            height: 0,
        })
    }

    /// Adds a frame.
    pub fn push(&mut self, frame: &ScreencastFrame) -> Result<()> {
        let started = *self.started.get_or_insert_with(Instant::now);
        // Fall back to the arrival time when the browser sends no timestamp.
        let timestamp = if frame.timestamp > 0.0 {
            frame.timestamp
        } else {
            started.elapsed().as_secs_f64()
        };
        let first = *self.first_timestamp.get_or_insert(timestamp);
        if self.width == 0 {
            if let Some((width, height)) = jpeg_size(&frame.data) {
                self.width = width;
                self.height = height;
            }
        }
        let target = ((timestamp - first).max(0.0) * f64::from(self.fps)).round() as u64;
        self.fill_to(target)?;
        self.pending = Some(frame.data.clone());
        self.captured += 1;
        Ok(())
    }

    /// Writes the last frame up to now and closes the file.
    pub fn finish(mut self) -> Result<VideoSummary> {
        if let Some(started) = self.started {
            let end = (started.elapsed().as_secs_f64() * f64::from(self.fps)).round() as u64;
            // At least one slot for the pending frame.
            self.fill_to(end.max(self.written + 1))?;
        }
        match self.sink.take() {
            None => {}
            Some(Sink::Avi(avi)) => avi.finish()?,
            Some(Sink::Ffmpeg { mut child, stdin }) => {
                drop(stdin);
                let status = child
                    .wait()
                    .map_err(|e| JugglerError::Io(format!("wait for ffmpeg: {e}")))?;
                if !status.success() {
                    return Err(JugglerError::Io(format!("ffmpeg exited with {status}")));
                }
            }
        }
        Ok(VideoSummary {
            path: self.path.clone(),
            frames: self.written,
            captured: self.captured,
            duration: Duration::from_secs_f64(self.written as f64 / f64::from(self.fps)),
            width: self.width,
            height: self.height,
        })
    }

    /// Repeats the pending frame until `target` frames are written.
    fn fill_to(&mut self, target: u64) -> Result<()> {
        let Some(data) = self.pending.as_ref() else {
            return Ok(());
        };
        while self.written < target {
            match &mut self.sink {
                None => return Err(JugglerError::Io("video already finished".into())),
                Some(Sink::Avi(avi)) => avi.write_frame(data)?,
                Some(Sink::Ffmpeg { stdin, .. }) => {
                    let stdin = stdin
                        .as_mut()
                        .ok_or_else(|| JugglerError::Io("ffmpeg stdin closed".into()))?;
                    stdin
                        .write_all(data)
                        .map_err(|e| JugglerError::Io(format!("write to ffmpeg: {e}")))?;
                }
            }
            self.written += 1;
        }
        Ok(())
    }
}

fn ffmpeg_command(ffmpeg: &Path, fps: u32, output: &Path) -> Command {
    let mut command = Command::new(ffmpeg);
    command
        .args(["-y", "-loglevel", "error", "-f", "mjpeg", "-framerate"])
        .arg(fps.to_string())
        .args(["-i", "-"]);
    let ext = output
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext != "gif" {
        // yuv420p needs even dimensions; it is what players expect.
        command.args([
            "-vf",
            "scale=trunc(iw/2)*2:trunc(ih/2)*2",
            "-pix_fmt",
            "yuv420p",
        ]);
    }
    command
        .arg(output)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    command
}

/// Width and height from a JPEG's SOF marker.
fn jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    if data.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut i = 2;
    while i + 4 <= data.len() {
        if data[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = data[i + 1];
        if marker == 0xFF {
            i += 1;
            continue;
        }
        let len = usize::from(u16::from_be_bytes([data[i + 2], data[i + 3]]));
        let is_sof = matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_sof {
            let seg = data.get(i + 4..i + 2 + len)?;
            let height = u16::from_be_bytes([*seg.get(1)?, *seg.get(2)?]);
            let width = u16::from_be_bytes([*seg.get(3)?, *seg.get(4)?]);
            return Some((u32::from(width), u32::from(height)));
        }
        i += 2 + len;
    }
    None
}

/// Minimal Motion-JPEG AVI (RIFF) writer: one video stream, an `idx1`
/// index, sizes patched on finish.
struct AviWriter {
    out: BufWriter<File>,
    fps: u32,
    /// (offset from the `movi` fourcc, size) per frame.
    index: Vec<(u32, u32)>,
    movi_pos: u64,
    pos: u64,
    max_frame: u32,
    width: u32,
    height: u32,
}

const AVIH_POS: u64 = 32; // payload of the 'avih' chunk
const STRH_POS: u64 = AVIH_POS + 56 + 20; // payload of 'strh'
const STRF_POS: u64 = STRH_POS + 56 + 8; // payload of 'strf'
const HEADER_LEN: u64 = STRF_POS + 40; // up to the 'movi' LIST

impl AviWriter {
    fn create(path: &Path, fps: u32) -> Result<Self> {
        let file = File::create(path)
            .map_err(|e| JugglerError::Io(format!("create {}: {e}", path.display())))?;
        let mut writer = Self {
            out: BufWriter::new(file),
            fps,
            index: Vec::new(),
            movi_pos: 0,
            pos: 0,
            max_frame: 0,
            width: 0,
            height: 0,
        };
        writer.write_headers().map_err(io_error)?;
        Ok(writer)
    }

    fn write_frame(&mut self, jpeg: &[u8]) -> Result<()> {
        if self.width == 0 {
            if let Some((width, height)) = jpeg_size(jpeg) {
                self.width = width;
                self.height = height;
            }
        }
        let size = u32::try_from(jpeg.len())
            .map_err(|_| JugglerError::Io("video frame too large".into()))?;
        let offset = u32::try_from(self.pos - self.movi_pos)
            .map_err(|_| JugglerError::Io("AVI file over 4 GiB".into()))?;
        self.index.push((offset, size));
        self.max_frame = self.max_frame.max(size);
        let result = (|| {
            self.out.write_all(b"00dc")?;
            self.out.write_all(&size.to_le_bytes())?;
            self.out.write_all(jpeg)?;
            if size % 2 == 1 {
                self.out.write_all(&[0])?;
            }
            Ok(())
        })();
        self.pos += 8 + u64::from(size) + u64::from(size % 2);
        result.map_err(io_error)
    }

    fn finish(mut self) -> Result<()> {
        self.finish_inner().map_err(io_error)
    }

    fn finish_inner(&mut self) -> std::io::Result<()> {
        let movi_end = self.pos;
        self.out.write_all(b"idx1")?;
        self.out
            .write_all(&(self.index.len() as u32 * 16).to_le_bytes())?;
        for (offset, size) in &self.index {
            self.out.write_all(b"00dc")?;
            self.out.write_all(&0x10u32.to_le_bytes())?; // AVIIF_KEYFRAME
            self.out.write_all(&offset.to_le_bytes())?;
            self.out.write_all(&size.to_le_bytes())?;
        }
        let file_end = movi_end + 8 + self.index.len() as u64 * 16;
        let frames = self.index.len() as u32;
        let buffer = self.max_frame + 8;

        self.patch(4, file_end as u32 - 8)?; // RIFF size
        self.patch(AVIH_POS + 4, buffer.saturating_mul(self.fps))?; // max bytes/sec
        self.patch(AVIH_POS + 16, frames)?; // total frames
        self.patch(AVIH_POS + 28, buffer)?; // suggested buffer
        self.patch(AVIH_POS + 32, self.width)?;
        self.patch(AVIH_POS + 36, self.height)?;
        self.patch(STRH_POS + 32, frames)?; // stream length
        self.patch(STRH_POS + 36, buffer)?;
        self.patch_u16(STRH_POS + 52, self.width.min(u32::from(u16::MAX)) as u16)?;
        self.patch_u16(STRH_POS + 54, self.height.min(u32::from(u16::MAX)) as u16)?;
        self.patch(STRF_POS + 4, self.width)?;
        self.patch(STRF_POS + 8, self.height)?;
        self.patch(STRF_POS + 20, self.width * self.height * 3)?;
        self.patch(self.movi_pos - 4, (movi_end - self.movi_pos) as u32)?; // movi LIST size
        self.out.flush()
    }

    fn patch(&mut self, at: u64, value: u32) -> std::io::Result<()> {
        self.out.seek(SeekFrom::Start(at))?;
        self.out.write_all(&value.to_le_bytes())?;
        self.out.seek(SeekFrom::End(0))?;
        Ok(())
    }

    fn patch_u16(&mut self, at: u64, value: u16) -> std::io::Result<()> {
        self.out.seek(SeekFrom::Start(at))?;
        self.out.write_all(&value.to_le_bytes())?;
        self.out.seek(SeekFrom::End(0))?;
        Ok(())
    }

    fn write_headers(&mut self) -> std::io::Result<()> {
        let micros = 1_000_000 / self.fps;
        let mut h = Vec::with_capacity(HEADER_LEN as usize + 12);
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&0u32.to_le_bytes()); // patched
        h.extend_from_slice(b"AVI ");
        h.extend_from_slice(b"LIST");
        h.extend_from_slice(&((HEADER_LEN - 20) as u32).to_le_bytes());
        h.extend_from_slice(b"hdrl");
        // avih
        h.extend_from_slice(b"avih");
        h.extend_from_slice(&56u32.to_le_bytes());
        for value in [micros, 0, 0, 0x10, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0] {
            h.extend_from_slice(&u32::to_le_bytes(value));
        }
        // strl
        h.extend_from_slice(b"LIST");
        h.extend_from_slice(&((4 + 8 + 56 + 8 + 40) as u32).to_le_bytes());
        h.extend_from_slice(b"strl");
        h.extend_from_slice(b"strh");
        h.extend_from_slice(&56u32.to_le_bytes());
        h.extend_from_slice(b"vids");
        h.extend_from_slice(b"MJPG");
        h.extend_from_slice(&0u32.to_le_bytes()); // flags
        h.extend_from_slice(&0u16.to_le_bytes()); // priority
        h.extend_from_slice(&0u16.to_le_bytes()); // language
        for value in [0u32, 1, self.fps, 0, 0, 0, u32::MAX, 0] {
            // initial frames, scale, rate, start, length, buffer, quality, sample size
            h.extend_from_slice(&value.to_le_bytes());
        }
        h.extend_from_slice(&[0u8; 8]); // rcFrame, patched
        h.extend_from_slice(b"strf");
        h.extend_from_slice(&40u32.to_le_bytes());
        h.extend_from_slice(&40u32.to_le_bytes()); // biSize
        h.extend_from_slice(&0u32.to_le_bytes()); // width
        h.extend_from_slice(&0u32.to_le_bytes()); // height
        h.extend_from_slice(&1u16.to_le_bytes()); // planes
        h.extend_from_slice(&24u16.to_le_bytes()); // bit count
        h.extend_from_slice(b"MJPG");
        h.extend_from_slice(&[0u8; 20]); // size image (patched), ppm, colors
        debug_assert_eq!(h.len() as u64, HEADER_LEN);
        h.extend_from_slice(b"LIST");
        h.extend_from_slice(&0u32.to_le_bytes()); // patched
        h.extend_from_slice(b"movi");
        self.out.write_all(&h)?;
        self.movi_pos = HEADER_LEN + 8;
        self.pos = self.movi_pos + 4;
        Ok(())
    }
}

fn io_error(e: std::io::Error) -> JugglerError {
    JugglerError::Io(format!("write video: {e}"))
}

/// A video being recorded; see [`crate::page::JugglerPage::record_video`].
pub struct VideoRecording {
    pub(crate) connection: std::sync::Arc<crate::connection::Connection>,
    pub(crate) session_id: String,
    pub(crate) stop: Option<tokio::sync::oneshot::Sender<()>>,
    pub(crate) task: tokio::task::JoinHandle<Result<VideoSummary>>,
}

impl VideoRecording {
    /// Stops the screencast and closes the video file.
    pub async fn stop(mut self) -> Result<VideoSummary> {
        // The page may already be closed; the file is still finished.
        let _ = self
            .connection
            .call(
                Some(&self.session_id),
                &crate::protocol::commands::StopScreencast {},
                crate::connection::DEFAULT_COMMAND_TIMEOUT,
            )
            .await;
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        (&mut self.task)
            .await
            .map_err(|e| JugglerError::Io(format!("video task: {e}")))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2x1 baseline JPEG header (SOI + SOF0), enough for `jpeg_size`.
    fn tiny_jpeg(width: u16, height: u16) -> Vec<u8> {
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00];
        data.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08]);
        data.extend_from_slice(&height.to_be_bytes());
        data.extend_from_slice(&width.to_be_bytes());
        data.extend_from_slice(&[0x01, 0x01, 0x11, 0x00, 0xFF, 0xD9]);
        data
    }

    fn frame(timestamp: f64) -> ScreencastFrame {
        ScreencastFrame {
            data: tiny_jpeg(320, 200),
            device_width: 320,
            device_height: 200,
            timestamp,
        }
    }

    #[test]
    fn reads_jpeg_size() {
        assert_eq!(jpeg_size(&tiny_jpeg(640, 480)), Some((640, 480)));
        assert_eq!(jpeg_size(b"not a jpeg"), None);
    }

    #[test]
    fn writes_a_valid_avi_with_repeated_frames() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.avi");
        let mut writer = VideoWriter::create(&path, &VideoOptions::default()).unwrap();
        writer.push(&frame(10.0)).unwrap();
        writer.push(&frame(10.5)).unwrap(); // 5 slots later at 10 fps
        let summary = writer.finish().unwrap();
        assert_eq!(summary.captured, 2);
        assert!(summary.frames >= 6, "{summary:?}");
        assert_eq!((summary.width, summary.height), (320, 200));

        let bytes = std::fs::read(&path).unwrap();
        let le = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(le(4) as usize, bytes.len() - 8);
        assert_eq!(&bytes[8..12], b"AVI ");
        assert_eq!(le(AVIH_POS as usize + 16) as u64, summary.frames);
        assert_eq!(le(AVIH_POS as usize + 32), 320);
        let movi = HEADER_LEN as usize;
        assert_eq!(&bytes[movi..movi + 4], b"LIST");
        assert_eq!(&bytes[movi + 8..movi + 12], b"movi");
        let idx = movi + 8 + le(movi + 4) as usize;
        assert_eq!(&bytes[idx..idx + 4], b"idx1");
        assert_eq!(le(idx + 4) as u64, summary.frames * 16);
        // First index entry points at the first '00dc' chunk.
        let first = movi + 8 + le(idx + 16) as usize;
        assert_eq!(&bytes[first..first + 4], b"00dc");
    }

    #[test]
    fn missing_ffmpeg_is_a_clear_error() {
        let dir = tempfile::tempdir().unwrap();
        let options = VideoOptions::default().with_ffmpeg("/nonexistent/ffmpeg");
        let err = VideoWriter::create(dir.path().join("out.mp4"), &options)
            .err()
            .unwrap()
            .to_string();
        assert!(err.contains("use .avi"), "{err}");
    }
}
