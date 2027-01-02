use std::ffi::OsString;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use diascope::thumbs::{VideoHwAccel, auto_hw_accel, skip_broken_hw_accel, video_hw_accel};
use iced::Task;
use iced::widget::image::Handle;
use tokio::sync::mpsc::{self, error::TrySendError};
use tokio_stream::wrappers::ReceiverStream;

const AUDIO_WARMUP: Duration = Duration::from_millis(120);
const ERRORS_KEPT: u64 = 16 << 10;
const FRAMES_PER_SECOND: u64 = 30;
const LARGEST_EDGE: f32 = 1920.0;
const NEAR_THE_END_MS: u64 = 250;
const RESIZE_PAUSE: Duration = Duration::from_millis(400);
const SOUND_END: Duration = Duration::from_millis(500);
const LATEST: Duration = Duration::from_secs(1);
// Progressive ffmpeg decode shortcuts used when playback falls behind real time.
const SHORTCUTS: [&[&str]; 2] = [
    &["-skip_loop_filter", "all", "-skip_frame", "noref"],
    &["-skip_loop_filter", "all", "-skip_frame", "nokey"],
];

#[derive(Debug, Clone)]
pub enum VideoEvent {
    Frame {
        session: u64,
        position_ms: u64,
        handle: Handle,
    },
    Ended(u64),
    Failed(u64, &'static str),
    SoundUnavailable(u64),
}

#[derive(Debug)]
pub struct VideoPlayer {
    pub media_id: u64,
    pub duration_ms: u64,
    pub position_ms: u64,
    pub is_playing: bool,
    pub is_muted: bool,
    pub frame: Option<Handle>,
    pub error: Option<String>,
    path: Option<PathBuf>,
    size: (u32, u32),
    resized: Option<Instant>,
    plays_after_scrub: bool,
    pending_play: Option<(u32, u32)>,
    playback: Option<Arc<Playback>>,
}

impl VideoPlayer {
    pub fn new(media_id: u64, duration_ms: Option<u64>) -> Self {
        Self {
            media_id,
            duration_ms: duration_ms.unwrap_or(0),
            position_ms: 0,
            is_playing: false,
            is_muted: false,
            frame: None,
            error: None,
            path: None,
            size: (0, 0),
            resized: None,
            plays_after_scrub: false,
            pending_play: None,
            playback: None,
        }
    }

    pub fn set_source(&mut self, path: PathBuf) {
        self.path = Some(path);
        self.error = None;
    }

    pub fn has_source(&self) -> bool {
        self.path.is_some()
    }

    pub fn find_length(&self) -> Task<(u64, u64)> {
        let (id, path) = (self.media_id, self.path.clone());
        let Some(path) = path.filter(|_| self.duration_ms == 0) else {
            return Task::none();
        };
        let probe = tokio::task::spawn_blocking(move || diascope::scanner::video_length(&path));
        Task::future(async move { probe.await.ok().flatten() })
            .and_then(move |length| Task::done((id, length)))
    }

    pub fn is_on(&self) -> bool {
        self.is_playing || self.plays_after_scrub || self.pending_play.is_some()
    }

    pub fn stop(&mut self) {
        self.is_playing = false;
        if let Some(playback) = self.playback.take() {
            playback.stop();
        }
    }

    pub fn toggle_play(&mut self, size: (u32, u32)) -> Task<VideoEvent> {
        if self.is_on() {
            self.plays_after_scrub = false;
            self.pending_play = None;
            self.stop();
            return Task::none();
        }
        // Pressing play right at the end restarts the clip from the beginning.
        if self.duration_ms > 0 && self.position_ms + NEAR_THE_END_MS >= self.duration_ms {
            self.position_ms = 0;
        }
        if self.path.is_none() {
            self.pending_play = Some(size);
            return Task::none();
        }
        self.start(size, true)
    }

    pub fn take_pending_play(&mut self) -> Task<VideoEvent> {
        let Some(size) = self.pending_play.take() else {
            return Task::none();
        };
        if self.path.is_some() {
            return self.start(size, true);
        }
        Task::none()
    }

    pub fn resize_paused(&mut self, size: (u32, u32)) -> Task<VideoEvent> {
        if !self.is_playing
            && self.frame.is_some()
            && self.path.is_some()
            && frame_size(size) != frame_size(self.size)
        {
            return self.start(size, false);
        }
        Task::none()
    }

    pub fn toggle_mute(&mut self, size: (u32, u32)) -> Task<VideoEvent> {
        self.is_muted = !self.is_muted;
        if self.is_playing {
            self.start(size, true)
        } else {
            Task::none()
        }
    }

    pub fn scrub_to(&mut self, position_ms: u64) {
        self.plays_after_scrub |= self.is_playing;
        self.pending_play = None;
        self.stop();
        self.position_ms = position_ms;
    }

    pub fn end_scrub(&mut self, size: (u32, u32)) -> Task<VideoEvent> {
        let plays = std::mem::take(&mut self.plays_after_scrub);
        self.start(size, plays)
    }

    pub fn fit_to(&mut self, size: (u32, u32)) -> Task<VideoEvent> {
        if !self.is_playing || size == self.size {
            self.resized = None;
            return Task::none();
        }
        if self.resized.get_or_insert_with(Instant::now).elapsed() < RESIZE_PAUSE {
            return Task::none();
        }
        self.start(size, true)
    }

    fn start(&mut self, size: (u32, u32), plays: bool) -> Task<VideoEvent> {
        self.stop();
        let Some(path) = self.path.clone() else {
            return Task::none();
        };
        self.is_playing = plays;
        self.error = None;
        self.size = size;
        self.resized = None;
        let playback = Arc::new(Playback::new());
        self.playback = Some(Arc::clone(&playback));
        let (tx, rx) = mpsc::channel(1);
        let job = Job {
            ffmpeg: "ffmpeg".into(),
            path,
            size: frame_size(size),
            start_ms: self.position_ms,
            duration_ms: self.duration_ms,
            plays,
            is_muted: self.is_muted,
            has_shown: self.frame.is_some(),
        };
        thread::spawn(move || {
            if let Some(end) = job.run(&playback, &tx) {
                let _ = tx.blocking_send(end);
            }
            playback.stop();
        });
        Task::run(ReceiverStream::new(rx), |event| event)
    }

    pub fn handle_event(&mut self, event: VideoEvent) {
        let playing = self.playback.as_ref().map(|playback| playback.session);
        let (VideoEvent::Frame { session, .. }
        | VideoEvent::Ended(session)
        | VideoEvent::Failed(session, _)
        | VideoEvent::SoundUnavailable(session)) = event;
        if playing != Some(session) {
            return;
        }
        match event {
            VideoEvent::Frame {
                position_ms,
                handle,
                ..
            } => {
                if self.is_playing {
                    self.position_ms = position_ms;
                }
                self.frame = Some(handle);
            }
            VideoEvent::Ended(_) => {
                self.stop();
                if self.duration_ms == 0 {
                    self.duration_ms = self.position_ms;
                }
                self.position_ms = self.duration_ms;
            }
            VideoEvent::Failed(_, message) => {
                self.stop();
                self.error = Some(message.to_owned());
            }
            VideoEvent::SoundUnavailable(_) => {}
        }
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Debug)]
struct Playback {
    session: u64,
    programs: Mutex<Option<Vec<Child>>>,
}

impl Playback {
    fn new() -> Self {
        static SESSIONS: AtomicU64 = AtomicU64::new(0);
        Self {
            session: SESSIONS.fetch_add(1, Ordering::Relaxed),
            programs: Mutex::new(Some(Vec::new())),
        }
    }

    fn programs(&self) -> MutexGuard<'_, Option<Vec<Child>>> {
        self.programs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn spawn(&self, command: &mut Command) -> io::Result<Option<Program>> {
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(command, diascope::CREATE_NO_WINDOW);
        let mut programs = self.programs();
        let Some(programs) = programs.as_mut() else {
            return Ok(None);
        };
        let mut child = command.stdin(Stdio::null()).spawn()?;
        let program = Program {
            id: child.id(),
            output: child.stdout.take(),
            errors: child.stderr.take().map(read_errors),
        };
        programs.push(child);
        Ok(Some(program))
    }

    fn end(&self, id: u32) {
        if let Some(programs) = self.programs().as_mut()
            && let Some(index) = programs.iter().position(|program| program.id() == id)
        {
            let mut program = programs.swap_remove(index);
            let _ = program.kill();
            let _ = program.wait();
        }
    }

    fn is_stopped(&self) -> bool {
        self.programs().is_none()
    }

    fn has_ended(&self) -> bool {
        self.programs().as_mut().is_none_or(|programs| {
            programs
                .iter_mut()
                .all(|program| !matches!(program.try_wait(), Ok(None)))
        })
    }

    fn stop(&self) {
        let Some(mut programs) = self.programs().take() else {
            return;
        };
        for program in &mut programs {
            let _ = program.kill();
        }
        thread::spawn(move || {
            for mut program in programs {
                let _ = program.wait();
            }
        });
    }
}

struct Program {
    id: u32,
    output: Option<ChildStdout>,
    errors: Option<thread::JoinHandle<String>>,
}

/// Keep the first errors and drain the rest, so that the program never waits
/// for a full pipe.
fn read_errors(mut stderr: ChildStderr) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut errors = Vec::new();
        let _ = stderr.by_ref().take(ERRORS_KEPT).read_to_end(&mut errors);
        let _ = io::copy(&mut stderr, &mut io::sink());
        String::from_utf8_lossy(&errors).into_owned()
    })
}

struct Job {
    ffmpeg: OsString,
    path: PathBuf,
    size: (u32, u32),
    start_ms: u64,
    duration_ms: u64,
    plays: bool,
    is_muted: bool,
    /// Whether an earlier run already showed a picture of this clip.
    has_shown: bool,
}

struct PooledFrame {
    data: Vec<u8>,
    pool: std::sync::mpsc::SyncSender<Vec<u8>>,
}

impl AsRef<[u8]> for PooledFrame {
    fn as_ref(&self) -> &[u8] {
        &self.data
    }
}

impl Drop for PooledFrame {
    fn drop(&mut self) {
        let data = std::mem::take(&mut self.data);
        if !data.is_empty() {
            let _ = self.pool.try_send(data);
        }
    }
}

impl Job {
    fn run(&self, playback: &Playback, tx: &mpsc::Sender<VideoEvent>) -> Option<VideoEvent> {
        let session = playback.session;
        let failed = |message| Some(VideoEvent::Failed(session, message));
        let mut accel = if self.ffmpeg == "ffmpeg" {
            video_hw_accel()
        } else {
            VideoHwAccel::None
        };
        let rotation = if accel != VideoHwAccel::None {
            diascope::scanner::video_rotation(&self.path)
        } else {
            0
        };
        let (pool_tx, pool_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(3);
        let mut audio_lead = Duration::ZERO;
        let mut current_shortcut: &[&str] = &[];
        let program =
            self.spawn_pictures(playback, self.start_ms, current_shortcut, accel, rotation);
        let Ok(pictures) = program else {
            return failed("Install ffmpeg to play videos here");
        };
        let mut pictures = pictures?;
        let (width, height) = self.size;
        let length = width as usize * height as usize * 4;
        let mut shortcuts = SHORTCUTS.iter();
        let mut clock = None;
        let mut first_ms = self.start_ms;
        let mut spawned = Instant::now();
        let mut startup = Duration::ZERO;
        let mut shown = 0;
        loop {
            let mut pixels = pool_rx.try_recv().unwrap_or_else(|_| vec![0; length]);
            if pixels.len() != length {
                pixels.resize(length, 0);
            }
            if pictures.output.as_mut()?.read_exact(&mut pixels).is_err() {
                if accel != VideoHwAccel::None && shown == 0 && !playback.is_stopped() {
                    playback.end(pictures.id);
                    let errors = pictures.errors.take().and_then(|errors| errors.join().ok());
                    skip_broken_hw_accel(accel, &errors.unwrap_or_default());
                    accel = VideoHwAccel::None;
                    spawned = Instant::now();
                    let next =
                        self.spawn_pictures(playback, first_ms, current_shortcut, accel, rotation);
                    pictures = next.ok().flatten()?;
                    continue;
                }
                break;
            }
            if shown == 0 {
                startup = spawned.elapsed();
            }
            let clock = *clock.get_or_insert_with(|| {
                if self.plays && !self.is_muted {
                    match playback.spawn(&mut self.sound()) {
                        Ok(Some(_)) => audio_lead = AUDIO_WARMUP,
                        Err(_) => {
                            let _ = tx.try_send(VideoEvent::SoundUnavailable(session));
                        }
                        _ => {}
                    }
                }
                Instant::now()
            });
            let position_ms = first_ms + shown * 1000 / FRAMES_PER_SECOND;
            let due = Duration::from_millis(position_ms - self.start_ms);
            let elapsed = clock.elapsed().saturating_sub(audio_lead);
            let late = elapsed.saturating_sub(due);
            if late > LATEST
                && let Some(shortcut) = shortcuts.next().copied()
            {
                current_shortcut = shortcut;
                playback.end(pictures.id);
                let ahead = elapsed + startup;
                first_ms = self.start_ms + ahead.as_millis() as u64;
                (spawned, shown) = (Instant::now(), 0);
                let next =
                    self.spawn_pictures(playback, first_ms, current_shortcut, accel, rotation);
                pictures = next.ok().flatten()?;
                continue;
            }
            thread::sleep(due.saturating_sub(elapsed));
            let frame = VideoEvent::Frame {
                session,
                position_ms,
                handle: Handle::from_rgba(
                    width,
                    height,
                    axum::body::Bytes::from_owner(PooledFrame {
                        data: pixels,
                        pool: pool_tx.clone(),
                    }),
                ),
            };
            if let Err(TrySendError::Closed(_)) = tx.try_send(frame) {
                return None;
            }
            shown += 1;
        }
        if !self.plays || playback.is_stopped() {
            return None;
        }
        // The sound may outlast the pictures, so a seek past the last one is the end.
        let is_past_the_end = self.start_ms > 0
            && (self.has_shown || (self.duration_ms > 0 && self.start_ms >= self.duration_ms))
            && self.path.exists();
        if clock.is_none() && !is_past_the_end {
            return failed("This video cannot be played here. Open it in your video player.");
        }
        let end = Instant::now();
        while !playback.has_ended() && end.elapsed() < SOUND_END {
            thread::sleep(Duration::from_millis(5));
        }
        Some(VideoEvent::Ended(session))
    }

    fn spawn_pictures(
        &self,
        playback: &Playback,
        start_ms: u64,
        shortcut: &[&str],
        accel: VideoHwAccel,
        rotation: i32,
    ) -> io::Result<Option<Program>> {
        let mut command = match accel {
            VideoHwAccel::Cuda => self.cuda_pictures(start_ms, shortcut, rotation),
            VideoHwAccel::Vaapi => self.vaapi_pictures(start_ms, shortcut, rotation),
            VideoHwAccel::None => self.pictures(start_ms, shortcut),
        };
        command.stderr(if accel == VideoHwAccel::None {
            Stdio::null()
        } else {
            Stdio::piped()
        });
        playback.spawn(&mut command)
    }

    fn cuda_pictures(&self, start_ms: u64, shortcut: &[&str], rotation: i32) -> Command {
        let (width, height) = self.size;
        let max_edge = width.max(height);
        let fill = fill_filter(width, height);
        let turn = match rotation {
            90 => "transpose=1,",
            180 => "hflip,vflip,",
            270 => "transpose=2,",
            _ => "",
        };
        let mut command = Command::new(&self.ffmpeg);
        command
            .args(["-loglevel", "error", "-noautorotate"])
            .args(["-hwaccel", "cuda", "-hwaccel_output_format", "cuda"])
            .args(shortcut)
            .args(["-ss", &seconds(start_ms), "-i"])
            .arg(&self.path)
            .args(["-an", "-sn", "-vf"])
            .arg(format!(
                "scale_cuda=w='min(iw,{max_edge})':h='min(ih,{max_edge})':format=nv12:\
                 force_original_aspect_ratio=decrease,\
                 hwdownload,format=nv12,{turn}fps={FRAMES_PER_SECOND},{fill}"
            ));
        if !self.plays {
            command.args(["-frames:v", "1"]);
        }
        command
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"])
            .stdout(Stdio::piped());
        command
    }

    #[cfg(target_os = "linux")]
    fn vaapi_pictures(&self, start_ms: u64, shortcut: &[&str], rotation: i32) -> Command {
        let (width, height) = self.size;
        let max_edge = width.max(height);
        let fill = fill_filter(width, height);
        let turn = match rotation {
            90 => "transpose=1,",
            180 => "hflip,vflip,",
            270 => "transpose=2,",
            _ => "",
        };
        let mut command = Command::new(&self.ffmpeg);
        command
            .args(["-loglevel", "error", "-vaapi_device", "/dev/dri/renderD128"])
            .args(["-noautorotate"])
            .args(["-hwaccel", "vaapi", "-hwaccel_output_format", "vaapi"])
            .args(shortcut)
            .args(["-ss", &seconds(start_ms), "-i"])
            .arg(&self.path)
            .args(["-an", "-sn", "-vf"])
            .arg(format!(
                "scale_vaapi=w='min(iw,{max_edge})':h='min(ih,{max_edge})':format=nv12:\
                 force_original_aspect_ratio=decrease,\
                 hwdownload,format=nv12,{turn}fps={FRAMES_PER_SECOND},{fill}"
            ));
        if !self.plays {
            command.args(["-frames:v", "1"]);
        }
        command
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"])
            .stdout(Stdio::piped());
        command
    }

    #[cfg(not(target_os = "linux"))]
    fn vaapi_pictures(&self, start_ms: u64, shortcut: &[&str], _rotation: i32) -> Command {
        self.pictures(start_ms, shortcut)
    }

    fn pictures(&self, start_ms: u64, shortcut: &[&str]) -> Command {
        let fill = fill_filter(self.size.0, self.size.1);
        let hwaccel: &[&str] = if self.ffmpeg == "ffmpeg" {
            auto_hw_accel()
        } else {
            &[]
        };
        let mut command = Command::new(&self.ffmpeg);
        command
            .args(["-loglevel", "error"])
            .args(hwaccel)
            .args(shortcut)
            .args(["-ss", &seconds(start_ms), "-i"])
            .arg(&self.path)
            .args(["-an", "-sn", "-vf"])
            .arg(format!("fps={FRAMES_PER_SECOND},{fill}"));
        if !self.plays {
            command.args(["-frames:v", "1"]);
        }
        command
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"])
            .stdout(Stdio::piped());
        command
    }

    fn sound(&self) -> Command {
        let mut command = Command::new("ffplay");
        command
            .args(["-loglevel", "quiet", "-nodisp", "-autoexit", "-vn", "-ss"])
            .arg(seconds(self.start_ms))
            .arg(&self.path)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }
}

fn fill_filter(width: u32, height: u32) -> String {
    format!(
        "scale=w='max(1,min({width},trunc({height}*dar+0.5)))':\
         h='max(1,min({height},trunc({width}/dar+0.5)))':\
         flags=fast_bilinear,setsar=1,pad={width}:{height}:-1:-1"
    )
}

fn seconds(ms: u64) -> String {
    format!("{:.3}", ms as f64 / 1000.0)
}

fn frame_size((width, height): (u32, u32)) -> (u32, u32) {
    let longest = width.max(height) as f32;
    let scale = (LARGEST_EDGE / longest).min(1.0);
    let edge = |edge: u32| ((edge as f32 * scale).round() as u32).max(1);
    (edge(width), edge(height))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (160, 90);

    fn clip(folder: &std::path::Path, name: &str, options: &[&str]) -> Option<PathBuf> {
        let path = folder.join(name);
        let made = Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i"])
            .args(["testsrc2=size=160x90:rate=30:duration=1"])
            .args(options)
            .arg(&path)
            .status();
        if made.is_ok_and(|status| status.success()) {
            return Some(path);
        }
        eprintln!("skipped: ffmpeg cannot make the clip");
        None
    }

    fn folder(name: &str) -> PathBuf {
        let name = format!("diascope-video-{name}-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn player(path: PathBuf, duration_ms: Option<u64>) -> VideoPlayer {
        let mut player = VideoPlayer::new(1, duration_ms);
        player.is_muted = true;
        player.set_source(path);
        player
    }

    async fn run(player: &mut VideoPlayer, task: Task<VideoEvent>) -> usize {
        use iced::futures::StreamExt;
        let mut events = iced_test::runtime::task::into_stream(task).expect("playback");
        let mut frames = 0;
        while let Some(action) = events.next().await {
            if let iced_test::runtime::Action::Output(event) = action {
                frames += usize::from(matches!(event, VideoEvent::Frame { .. }));
                player.handle_event(event);
            }
        }
        frames
    }

    #[test]
    fn frames_are_as_large_as_shown_up_to_a_limit() {
        assert_eq!(frame_size((1237, 696)), (1237, 696));
        assert_eq!(frame_size((3840, 2160)), (1920, 1080));
        assert_eq!(frame_size((2160, 3840)), (1080, 1920));
        assert_eq!(frame_size((1, 9000)), (1, 1920));
    }

    #[tokio::test]
    async fn a_clip_plays_to_its_end_and_again() {
        let folder = folder("plays");
        let Some(path) = clip(&folder, "clip.mp4", &[]) else {
            return;
        };
        let mut player = player(path, None);
        for _ in 0..2 {
            let play = player.toggle_play(SIZE);
            assert!(player.is_playing);
            assert!(run(&mut player, play).await > 10);
            assert!(!player.is_playing && player.error.is_none());
            assert!(
                (900..=1100).contains(&player.position_ms),
                "{}",
                player.position_ms
            );
            assert_eq!(player.duration_ms, player.position_ms);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[tokio::test]
    async fn a_scrub_shows_one_picture_and_goes_on_only_when_it_played() {
        let folder = folder("scrub");
        let Some(path) = clip(&folder, "clip.mp4", &[]) else {
            return;
        };
        let mut player = player(path, Some(1000));
        for position in [100, 300, 500] {
            player.scrub_to(position);
            assert!(player.playback.is_none());
        }
        let seek = player.end_scrub(SIZE);
        assert_eq!(run(&mut player, seek).await, 1);
        assert_eq!((player.is_playing, player.position_ms), (false, 500));

        let _playing = player.toggle_play(SIZE);
        player.scrub_to(700);
        player.scrub_to(600);
        assert!(player.is_on() && !player.is_playing);
        let seek = player.end_scrub(SIZE);
        assert!(player.is_playing);
        assert!(run(&mut player, seek).await > 3);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[tokio::test]
    async fn a_scrub_past_the_last_picture_ends_the_clip() {
        let folder = folder("tail");
        let sound = ["-f", "lavfi", "-i", "sine=duration=1.3"];
        let Some(path) = clip(&folder, "clip.mp4", &sound) else {
            return;
        };
        let mut player = player(path, Some(1300));
        let first = player.end_scrub(SIZE);
        assert_eq!(run(&mut player, first).await, 1);
        let _playing = player.toggle_play(SIZE);
        player.scrub_to(1100);
        let seek = player.end_scrub(SIZE);
        assert_eq!(run(&mut player, seek).await, 0);
        assert_eq!((player.is_playing, player.position_ms), (false, 1300));
        assert_eq!(player.error, None);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[tokio::test]
    async fn a_broken_clip_says_so() {
        let folder = folder("broken");
        if clip(&folder, "clip.mp4", &[]).is_none() {
            return;
        }
        let path = folder.join("broken.mp4");
        std::fs::write(&path, "no video").unwrap();
        let mut player = player(path, Some(5000));
        let play = player.toggle_play(SIZE);
        assert_eq!(run(&mut player, play).await, 0);
        assert_eq!((player.is_playing, player.position_ms), (false, 0));
        assert!(
            player
                .error
                .as_deref()
                .unwrap()
                .contains("cannot be played")
        );
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[tokio::test]
    async fn stretched_pixels_fill_their_real_shape() {
        let folder = folder("stretched");
        let options = ["-vf", "drawbox=color=white:t=fill,setsar=2"];
        let Some(path) = clip(&folder, "clip.mp4", &options) else {
            return;
        };
        let mut player = player(path, Some(1000));
        let seek = player.end_scrub((320, 90));
        assert_eq!(run(&mut player, seek).await, 1);
        let Some(Handle::Rgba { pixels, .. }) = &player.frame else {
            panic!("no picture");
        };
        assert!(pixels.iter().all(|&color| color > 200), "black bars");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[tokio::test]
    async fn a_rotated_clip_plays_upright() {
        let folder = folder("rotated");
        let raw = folder.join("raw.mp4");
        let rot = folder.join("rot.mp4");
        let made = Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i"])
            .args(["testsrc2=size=320x180:rate=30:duration=1"])
            .args(["-vf", "drawbox=color=white:t=fill"])
            .arg(&raw)
            .status()
            .is_ok_and(|status| status.success());
        let turned = made
            && Command::new("ffmpeg")
                .args(["-loglevel", "error", "-y", "-display_rotation", "-90", "-i"])
                .arg(&raw)
                .args(["-c", "copy"])
                .arg(&rot)
                .status()
                .is_ok_and(|status| status.success());
        if !turned {
            eprintln!("skipped: ffmpeg cannot make a rotated clip");
            return;
        }
        assert_eq!(diascope::scanner::video_rotation(&rot), 90);
        let mut player = player(rot, Some(1000));
        let seek = player.end_scrub((180, 320));
        assert_eq!(run(&mut player, seek).await, 1);
        let Some(Handle::Rgba { pixels, .. }) = &player.frame else {
            panic!("no picture");
        };
        assert!(pixels.iter().all(|&color| color > 200), "black bars");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_slow_computer_catches_up_with_the_sound() {
        use std::os::unix::fs::PermissionsExt;
        let folder = folder("slow");
        let Some(path) = clip(&folder, "clip.mp4", &["-vf", "loop=4:30", "-g", "15"]) else {
            return;
        };
        let slow = folder.join("slow-ffmpeg");
        let script = "#!/bin/sh\ncase \"$*\" in *skip_frame*) exec ffmpeg \"$@\";; esac\n\
                      exec ffmpeg -readrate 0.25 \"$@\"\n";
        std::fs::write(&slow, script).unwrap();
        std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o700)).unwrap();
        let job = Job {
            ffmpeg: slow.into(),
            path,
            size: SIZE,
            start_ms: 0,
            plays: true,
            duration_ms: 5_000,
            is_muted: true,
            has_shown: false,
        };
        let (tx, mut rx) = mpsc::channel(500);
        let end = job.run(&Playback::new(), &tx);
        drop(tx);
        assert!(matches!(end, Some(VideoEvent::Ended(_))), "{end:?}");
        let mut last = 0;
        while let Ok(VideoEvent::Frame { position_ms, .. }) = rx.try_recv() {
            assert!(position_ms >= last, "went back");
            last = position_ms;
        }
        assert!((4_700..=5_100).contains(&last), "{last}");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn stopping_ends_the_programs_at_once() {
        let playback = Playback::new();
        let mut wait = if cfg!(windows) {
            let mut wait = Command::new("ping");
            wait.args(["-n", "60", "127.0.0.1"]);
            wait
        } else {
            let mut wait = Command::new("sleep");
            wait.arg("60");
            wait
        };
        let mut output = playback
            .spawn(wait.stdout(Stdio::piped()))
            .unwrap()
            .unwrap()
            .output
            .unwrap();
        assert!(!playback.has_ended());
        let start = Instant::now();
        playback.stop();
        let _ = output.read_to_end(&mut Vec::new());
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(playback.is_stopped() && playback.has_ended());
        assert!(playback.spawn(&mut wait).unwrap().is_none(), "too late");
    }

    #[tokio::test]
    async fn play_before_source_starts_when_source_arrives() {
        let folder = folder("pending");
        let Some(path) = clip(&folder, "clip.mp4", &[]) else {
            return;
        };
        let mut player = VideoPlayer::new(1, None);
        player.is_muted = true;
        let _ = player.toggle_play(SIZE);
        assert!(player.is_on() && !player.is_playing);
        assert!(player.playback.is_none(), "nothing to play yet");
        player.set_source(path);
        let play = player.take_pending_play();
        assert!(player.is_playing && player.is_on());
        assert!(run(&mut player, play).await > 10);
        assert!(!player.is_playing && player.error.is_none());
        let _ = player.take_pending_play();
        assert!(player.playback.is_none(), "played only once");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn events_of_an_earlier_playback_are_ignored() {
        let mut player = VideoPlayer::new(7, Some(5_000));
        let (old, new) = (Playback::new(), Arc::new(Playback::new()));
        let (old, session) = (old.session, new.session);
        player.playback = Some(new);
        player.is_playing = true;
        let frame = |session| VideoEvent::Frame {
            session,
            position_ms: 1_234,
            handle: Handle::from_rgba(1, 1, vec![0; 4]),
        };
        player.handle_event(frame(old));
        player.handle_event(VideoEvent::Ended(old));
        player.handle_event(VideoEvent::Failed(old, "old"));
        assert!(player.is_playing && player.frame.is_none() && player.error.is_none());
        player.handle_event(frame(session));
        assert_eq!((player.position_ms, player.frame.is_some()), (1_234, true));
        player.handle_event(VideoEvent::Ended(session));
        assert_eq!((player.position_ms, player.is_playing), (5_000, false));
    }
}
