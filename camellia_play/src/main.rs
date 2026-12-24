// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Camellia Play — libcosmic media player with an embedded Flatland video
//! viewport backed by `camellia-media-player`.
//!
//! Plays the bundled sample video (`/pkg/data/sample.mp4`) by default, opens
//! local media files via Camellia's system file chooser (or Open With / dock
//! drop), and downloads + plays pasted `http://` / `https://` URLs.

use anyhow::{Context, Result};
use camellia_l10n::fl;
use camellia_play_config::Config;
use cosmic::app::{Core, Settings, Task};
use cosmic::dialog::file_chooser::{self, FileFilter};
use cosmic::iced::futures::channel::mpsc;
use cosmic::iced::futures::{StreamExt, TryStreamExt};
use cosmic::iced::{Alignment, Color, Length, Rectangle, Size, Subscription};
use cosmic::widget::{Id, button, column, container, icon, row, slider, text, text_input};
use cosmic::{Application, Element};
use fidl::endpoints::Proxy;
use fuchsia_component::client::connect_to_protocol;
use fuchsia_inspect::{Property, StringProperty};
use fuchsia_scenic::flatland::ViewCreationTokenPair;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Duration;

camellia_l10n::catalogue!();

const CACHE_FILE_PATH: &str = "/tmp/video_cache.mp4";
const SAMPLE_VIDEO_PATH: &str = "/pkg/data/sample.mp4";
const VIDEO_VIEWPORT_NAME: &str = "video";
/// Cap downloaded remote media at 128 MiB so a misbehaving URL cannot fill `/tmp`.
const MAX_DOWNLOAD_BYTES: usize = 128 * 1024 * 1024;
const NS_PER_SEC: f64 = 1_000_000_000.0;

fn video_area_id() -> Id {
    Id::new("camellia-play-video-area")
}

#[derive(Clone, Debug)]
enum PlayerCmd {
    LoadFile { path: String, label: String },
    LoadUrl(String),
    Play,
    Pause,
    Seek(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Timeline {
    subject_time: i64,
    reference_time: i64,
    subject_delta: u32,
    reference_delta: u32,
}

impl Timeline {
    fn is_playing(&self) -> bool {
        self.subject_delta != 0 && self.reference_delta != 0
    }

    fn position_ns(&self, now_ns: i64, duration_ns: i64) -> i64 {
        let raw = if self.is_playing() {
            let elapsed = now_ns.saturating_sub(self.reference_time) as i128;
            let scaled =
                elapsed * i128::from(self.subject_delta) / i128::from(self.reference_delta);
            (i128::from(self.subject_time) + scaled).clamp(i64::MIN as i128, i64::MAX as i128)
                as i64
        } else {
            self.subject_time
        };
        if duration_ns > 0 { raw.clamp(0, duration_ns) } else { raw.max(0) }
    }
}

#[derive(Clone, Debug)]
enum PlayerEvent {
    Loading(String),
    Loaded { label: String },
    Status { duration_ns: i64, end_of_stream: bool, timeline: Option<Timeline> },
    Error(String),
}

static CMD_TX: OnceLock<mpsc::UnboundedSender<PlayerCmd>> = OnceLock::new();
static EVENT_RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<PlayerEvent>>>> = OnceLock::new();

fn send_cmd(cmd: PlayerCmd) {
    if let Some(tx) = CMD_TX.get() {
        let _ = tx.unbounded_send(cmd);
    }
}

fn open_fresh_player(
    ev_tx: &mpsc::UnboundedSender<PlayerEvent>,
) -> Result<fidl_camellia_media_playback::PlayerProxy> {
    let player = connect_to_protocol::<fidl_camellia_media_playback::PlayerMarker>()
        .context("connecting to the media service")?;
    let pair = ViewCreationTokenPair::new().context("creating the video viewport")?;
    player.create_view2(pair.view_creation_token).context("CreateView2")?;
    winit_fuchsia_runtime::shell::embed_child_viewport(
        VIDEO_VIEWPORT_NAME,
        pair.viewport_creation_token,
    )
    .map_err(|e| anyhow::anyhow!("embedding the video viewport: {e}"))?;

    let mut events = player.take_event_stream();
    let status_tx = ev_tx.clone();
    fuchsia_async::Scope::current().spawn_local(async move {
        while let Ok(Some(ev)) = events.try_next().await {
            let fidl_camellia_media_playback::PlayerEvent::OnStatusChanged { player_status } = ev;
            let timeline = player_status.timeline_function.map(|tf| Timeline {
                subject_time: tf.subject_time,
                reference_time: tf.reference_time,
                subject_delta: tf.subject_delta,
                reference_delta: tf.reference_delta,
            });
            let _ = status_tx.unbounded_send(PlayerEvent::Status {
                duration_ns: player_status.duration,
                end_of_stream: player_status.end_of_stream,
                timeline,
            });
        }
    });
    Ok(player)
}

fn start_player_worker(initial_source: String) {
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded::<PlayerCmd>();
    let (ev_tx, ev_rx) = mpsc::unbounded::<PlayerEvent>();
    let _ = CMD_TX.set(cmd_tx);
    let _ = EVENT_RX.set(Mutex::new(Some(ev_rx)));

    let started = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        let mut player: Option<fidl_camellia_media_playback::PlayerProxy> = None;

        // Kick off the initial source (bundled sample by default).
        let initial_cmd = if is_http_url(&initial_source) {
            PlayerCmd::LoadUrl(initial_source)
        } else {
            let label = display_label_for_path(&initial_source);
            PlayerCmd::LoadFile { path: initial_source, label }
        };
        handle_player_cmd(&mut player, &ev_tx, initial_cmd).await;

        while let Some(cmd) = cmd_rx.next().await {
            handle_player_cmd(&mut player, &ev_tx, cmd).await;
        }
    });
    if let Err(e) = started {
        log::warn!("camellia_play: failed to start player worker: {e}");
    }
}

/// Play the file at `path`, called `label` on screen; why it cannot is the
/// log's, that it cannot is the window's.
fn play_file(
    player_slot: &mut Option<fidl_camellia_media_playback::PlayerProxy>,
    ev_tx: &mpsc::UnboundedSender<PlayerEvent>,
    path: &str,
    label: String,
) {
    let started = open_file_channel(path).and_then(|file| {
        // Each new source gets a fresh Player isolate so Flatland video
        // dimensions and audio_core payload buffer IDs start clean.
        *player_slot = None;
        let player = open_fresh_player(ev_tx)?;
        player.set_file_source(file).context("SetFileSource")?;
        Ok(player)
    });
    let event = match started {
        Ok(player) => {
            let _ = player.play();
            *player_slot = Some(player);
            PlayerEvent::Loaded { label }
        }
        Err(e) => {
            log::warn!("camellia_play: cannot play: {e:#}");
            PlayerEvent::Error(fl!("cannot-play", name = label))
        }
    };
    let _ = ev_tx.unbounded_send(event);
}

async fn handle_player_cmd(
    player_slot: &mut Option<fidl_camellia_media_playback::PlayerProxy>,
    ev_tx: &mpsc::UnboundedSender<PlayerEvent>,
    cmd: PlayerCmd,
) {
    match cmd {
        PlayerCmd::LoadFile { path, label } => {
            let _ =
                ev_tx.unbounded_send(PlayerEvent::Loading(fl!("opening", name = label.as_str())));
            play_file(player_slot, ev_tx, &path, label);
        }
        PlayerCmd::LoadUrl(url) => {
            let trimmed = url.trim().to_string();
            if !is_http_url(&trimmed) {
                let _ = ev_tx.unbounded_send(PlayerEvent::Error(fl!("url-needed")));
                return;
            }
            let label = display_label_for_url(&trimmed);
            let _ = ev_tx
                .unbounded_send(PlayerEvent::Loading(fl!("downloading", name = label.as_str())));
            if let Err(e) = download_url(&trimmed, CACHE_FILE_PATH).await {
                log::warn!("camellia_play: download failed: {e:#}");
                let text = if e.is::<TooLarge>() {
                    let limit = camellia_l10n::format::bytes(MAX_DOWNLOAD_BYTES as u64);
                    fl!("too-large", name = label, limit = limit)
                } else {
                    fl!("cannot-download", name = label)
                };
                let _ = ev_tx.unbounded_send(PlayerEvent::Error(text));
                return;
            }
            play_file(player_slot, ev_tx, CACHE_FILE_PATH, label);
        }
        PlayerCmd::Play => {
            if let Some(player) = player_slot.as_ref() {
                if let Err(e) = player.play() {
                    log::warn!("camellia_play: Play failed: {e:?}");
                }
            }
        }
        PlayerCmd::Pause => {
            if let Some(player) = player_slot.as_ref() {
                if let Err(e) = player.pause() {
                    log::warn!("camellia_play: Pause failed: {e:?}");
                }
            }
        }
        PlayerCmd::Seek(pos_ns) => {
            if let Some(player) = player_slot.as_ref() {
                if let Err(e) = player.seek(pos_ns.max(0)) {
                    log::warn!("camellia_play: Seek failed: {e:?}");
                }
            }
        }
    }
}

fn player_events_stream() -> impl cosmic::iced::futures::Stream<Item = PlayerEvent> + Send {
    cosmic::iced::futures::stream::poll_fn(|cx| {
        let Some(slot) = EVENT_RX.get() else {
            return std::task::Poll::Pending;
        };
        let mut guard = match slot.lock() {
            Ok(g) => g,
            Err(_) => return std::task::Poll::Ready(None),
        };
        match guard.as_mut() {
            Some(rx) => rx.poll_next_unpin(cx),
            None => std::task::Poll::Pending,
        }
    })
}

fn is_http_url(s: &str) -> bool {
    let trimmed = s.trim();
    trimmed.starts_with("http://") || trimmed.starts_with("https://")
}

fn display_label_for_path(path: &str) -> String {
    if path == SAMPLE_VIDEO_PATH {
        return fl!("sample-video");
    }
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string())
}

fn display_label_for_url(url: &str) -> String {
    let without_query = url.split('?').next().unwrap_or(url);
    without_query
        .rsplit('/')
        .next()
        .filter(|seg| !seg.is_empty() && seg.contains('.'))
        .map(ToString::to_string)
        .unwrap_or_else(|| url.to_string())
}

fn format_time(ns: i64) -> String {
    let total_secs = (ns.max(0) as u64) / 1_000_000_000;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 { format!("{hours}:{mins:02}:{secs:02}") } else { format!("{mins:02}:{secs:02}") }
}

/// The download is over [`MAX_DOWNLOAD_BYTES`].
#[derive(Debug)]
struct TooLarge;

impl std::fmt::Display for TooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "over {MAX_DOWNLOAD_BYTES} bytes")
    }
}

impl std::error::Error for TooLarge {}

async fn download_url(url_str: &str, dest_path: &str) -> Result<()> {
    let client = fuchsia_hyper::new_https_client();
    let uri = url_str
        .parse::<hyper::Uri>()
        .map_err(|e| anyhow::anyhow!("Invalid URL '{url_str}': {e}"))?;

    log::info!("Downloading media from {url_str} to {dest_path}...");
    let response = client.get(uri).await.map_err(|e| anyhow::anyhow!("HTTP GET failed: {e}"))?;

    if !response.status().is_success() {
        return Err(anyhow::anyhow!("HTTP status {}", response.status()));
    }

    let mut file =
        File::create(dest_path).with_context(|| format!("creating cache file '{dest_path}'"))?;

    use http_body_util::BodyExt as _;
    let mut body = response.into_body();
    let mut written: usize = 0;
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| anyhow::anyhow!("Read error: {e}"))?;
        if let Some(chunk) = frame.data_ref() {
            written = written.saturating_add(chunk.len());
            if written > MAX_DOWNLOAD_BYTES {
                return Err(TooLarge.into());
            }
            file.write_all(chunk).context("writing cache file")?;
        }
    }
    log::info!("Download completed ({written} bytes).");
    Ok(())
}

fn open_file_channel(path: &str) -> Result<zx::Channel> {
    let file_proxy = fuchsia_fs::file::open_in_namespace(path, fuchsia_fs::PERM_READABLE)
        .with_context(|| format!("opening '{path}'"))?;
    let client_end =
        file_proxy.into_client_end().map_err(|_| anyhow::anyhow!("file proxy into_client_end"))?;
    Ok(client_end.into_channel())
}

/// What tests read (`play/source` in Inspect): the bundled sample's name once
/// it plays; empty for anything else, whose name is the user's.
fn publish_source(label: &str) {
    static SOURCE: LazyLock<(fuchsia_inspect::Node, StringProperty)> = LazyLock::new(|| {
        let node = fuchsia_inspect::component::inspector().root().create_child("play");
        let source = node.create_string("source", "");
        (node, source)
    });
    SOURCE.1.set(if label == fl!("sample-video") { label } else { "" });
}

fn measure_video_area() -> Task<Message> {
    cosmic::iced::widget::container::visible_bounds(video_area_id())
        .map(|b| cosmic::Action::App(Message::VideoBounds(b)))
}

#[derive(Clone, Debug)]
enum Message {
    UrlChanged(String),
    LoadUrl,
    OpenFileDialog,
    FilePicked(Result<String, String>),
    LoadSample,
    TogglePlayPause,
    Restart,
    Seek(f64),
    Tick,
    Player(PlayerEvent),
    VideoBounds(Option<Rectangle>),
    WindowResized,
}

struct PlayApp {
    core: Core,
    url_input: String,
    source_label: String,
    status_text: String,
    loading: bool,
    playing: bool,
    end_of_stream: bool,
    duration_ns: i64,
    position_ns: i64,
    timeline: Option<Timeline>,
}

impl PlayApp {
    /// Play a file of this device (the bundled sample is one).
    fn open(&mut self, path: String) {
        let label = display_label_for_path(&path);
        self.source_label = label.clone();
        self.status_text = fl!("opening", name = label.as_str());
        self.loading = true;
        send_cmd(PlayerCmd::LoadFile { path, label });
    }

    fn sync_position(&mut self) {
        if let Some(tl) = self.timeline {
            let now_ns = zx::MonotonicInstant::get().into_nanos();
            self.position_ns = tl.position_ns(now_ns, self.duration_ns);
        }
    }
}

impl Application for PlayApp {
    type Executor = cosmic::executor::Default;
    type Flags = String;
    type Message = Message;

    const APP_ID: &'static str = "org.camelliadesktop.Play";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, initial_source: String) -> (Self, Task<Message>) {
        core.set_header_title("Camellia Play".to_string());
        let label = if is_http_url(&initial_source) {
            display_label_for_url(&initial_source)
        } else {
            display_label_for_path(&initial_source)
        };
        let url_input =
            if is_http_url(&initial_source) { initial_source.clone() } else { String::new() };
        start_player_worker(initial_source);
        let app = Self {
            core,
            url_input,
            source_label: label.clone(),
            status_text: fl!("opening", name = label),
            loading: true,
            playing: false,
            end_of_stream: false,
            duration_ns: 0,
            position_ns: 0,
            timeline: None,
        };
        (app, measure_video_area())
    }

    fn dbus_activation(&mut self, msg: cosmic::dbus_activation::Message) -> Task<Message> {
        if let cosmic::dbus_activation::Details::Open { url } = msg.msg {
            if let Some(path) = url.first().and_then(|u| u.to_file_path().ok()) {
                self.open(path.to_string_lossy().into_owned());
            }
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            Subscription::run(player_events_stream).map(Message::Player),
            cosmic::iced::event::listen_with(|event, _, _| match event {
                cosmic::iced::Event::Window(cosmic::iced::window::Event::Resized(_)) => {
                    Some(Message::WindowResized)
                }
                _ => None,
            }),
        ];
        if self.playing {
            subs.push(cosmic::iced::time::every(Duration::from_millis(250)).map(|_| Message::Tick));
        }
        Subscription::batch(subs)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::UrlChanged(v) => {
                self.url_input = v;
            }
            Message::LoadUrl => {
                let url = self.url_input.trim().to_string();
                if !url.is_empty() {
                    self.loading = true;
                    send_cmd(PlayerCmd::LoadUrl(url));
                }
            }
            Message::OpenFileDialog => {
                return Task::perform(
                    async move {
                        let media = FileFilter::new(&fl!("media-files"))
                            .glob("*.mp4")
                            .glob("*.mkv")
                            .glob("*.webm")
                            .glob("*.mov")
                            .glob("*.mp3")
                            .glob("*.wav")
                            .glob("*.ogg")
                            .glob("*.flac");
                        let all = FileFilter::new(&fl!("all-files")).glob("*");
                        let dialog = file_chooser::open::Dialog::new()
                            .title(fl!("choose-file"))
                            .filter(media)
                            .filter(all);
                        match dialog.open_file().await {
                            Ok(resp) => resp
                                .url()
                                .to_file_path()
                                .map(|p| p.to_string_lossy().into_owned())
                                .map_err(|()| fl!("cannot-choose")),
                            Err(file_chooser::Error::Cancelled) => Err(String::new()),
                            Err(e) => {
                                log::warn!("camellia_play: the file chooser: {e}");
                                Err(fl!("cannot-choose"))
                            }
                        }
                    },
                    |res| cosmic::Action::App(Message::FilePicked(res)),
                );
            }
            Message::FilePicked(Ok(path)) => {
                self.open(path);
            }
            Message::FilePicked(Err(msg)) => {
                if !msg.is_empty() {
                    self.status_text = msg;
                }
            }
            Message::LoadSample => {
                self.open(SAMPLE_VIDEO_PATH.to_string());
            }
            Message::TogglePlayPause => {
                if self.playing {
                    send_cmd(PlayerCmd::Pause);
                } else {
                    if self.end_of_stream {
                        send_cmd(PlayerCmd::Seek(0));
                    }
                    send_cmd(PlayerCmd::Play);
                }
            }
            Message::Restart => {
                self.position_ns = 0;
                self.end_of_stream = false;
                send_cmd(PlayerCmd::Seek(0));
                send_cmd(PlayerCmd::Play);
            }
            Message::Seek(secs) => {
                let pos_ns = (secs * NS_PER_SEC).round() as i64;
                self.position_ns = pos_ns.clamp(0, self.duration_ns.max(0));
                self.end_of_stream = false;
                send_cmd(PlayerCmd::Seek(self.position_ns));
            }
            Message::Tick => {
                self.sync_position();
            }
            Message::Player(ev) => match ev {
                PlayerEvent::Loading(msg) => {
                    self.loading = true;
                    self.status_text = msg;
                }
                PlayerEvent::Loaded { label } => {
                    self.loading = false;
                    publish_source(&label);
                    self.source_label = label.clone();
                    self.status_text = label;
                    return measure_video_area();
                }
                PlayerEvent::Status { duration_ns, end_of_stream, timeline } => {
                    self.duration_ns = duration_ns;
                    self.end_of_stream = end_of_stream;
                    self.timeline = timeline;
                    self.playing = timeline.is_some_and(|t| t.is_playing()) && !end_of_stream;
                    self.sync_position();
                    if end_of_stream && !self.loading {
                        self.status_text = fl!("finished", name = self.source_label.as_str());
                    } else if !self.loading {
                        self.status_text = self.source_label.clone();
                    }
                }
                PlayerEvent::Error(err) => {
                    self.loading = false;
                    self.playing = false;
                    self.status_text = err;
                }
            },
            Message::VideoBounds(Some(b)) => {
                if b.width >= 2.0 && b.height >= 2.0 {
                    winit_fuchsia_runtime::shell::place_child_viewport(
                        VIDEO_VIEWPORT_NAME,
                        b.x,
                        b.y,
                        b.width,
                        b.height,
                    );
                }
            }
            Message::VideoBounds(None) => {}
            Message::WindowResized => {
                return measure_video_area();
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();

        // Top toolbar: Open local file, paste URL + Load, Sample video.
        let top_bar = container(
            row::with_capacity(4)
                .spacing(spacing.space_xs)
                .align_y(Alignment::Center)
                .push(
                    button::standard(fl!("open"))
                        .leading_icon(icon::from_name("document-open-symbolic").size(16))
                        .on_press(Message::OpenFileDialog),
                )
                .push(
                    text_input(fl!("url-hint"), &self.url_input)
                        .on_input(Message::UrlChanged)
                        .on_submit(|_| Message::LoadUrl)
                        .width(Length::Fill),
                )
                .push(button::suggested(fl!("load")).on_press_maybe(
                    (!self.url_input.trim().is_empty()).then_some(Message::LoadUrl),
                ))
                .push(button::standard(fl!("sample")).on_press(Message::LoadSample)),
        )
        .padding([spacing.space_xs, spacing.space_s])
        .width(Length::Fill);

        // Center: black letterbox slot where the Flatland child viewport sits.
        let video_slot =
            container(container(text::caption("")).width(Length::Fill).height(Length::Fill))
                .id(video_area_id())
                .width(Length::Fill)
                .height(Length::Fill)
                .class(cosmic::theme::Container::custom(|_| container::Style {
                    background: Some(Color::BLACK.into()),
                    ..Default::default()
                }));

        // Bottom transport bar: Play/Pause, Restart, seek slider, timestamps, status.
        let play_icon = if self.playing {
            "media-playback-pause-symbolic"
        } else {
            "media-playback-start-symbolic"
        };
        let dur_secs = (self.duration_ns.max(0) as f64) / NS_PER_SEC;
        let pos_secs = (self.position_ns.max(0) as f64) / NS_PER_SEC;
        let slider_max = dur_secs.max(1.0);
        let seek_slider = slider(0.0..=slider_max, pos_secs.clamp(0.0, slider_max), Message::Seek)
            .step(0.5)
            .width(Length::Fill);

        let transport = row::with_capacity(5)
            .spacing(spacing.space_xs)
            .align_y(Alignment::Center)
            .push(
                button::icon(icon::from_name(play_icon).size(18))
                    .on_press(Message::TogglePlayPause),
            )
            .push(
                button::icon(icon::from_name("media-skip-backward-symbolic").size(16))
                    .on_press(Message::Restart),
            )
            .push(text::caption(format_time(self.position_ns)))
            .push(seek_slider)
            .push(text::caption(format_time(self.duration_ns)));

        let bottom_bar = container(
            column::with_capacity(2)
                .spacing(spacing.space_xxxs)
                .push(transport)
                .push(text::caption(&self.status_text)),
        )
        .padding([spacing.space_xs, spacing.space_s])
        .width(Length::Fill);

        column::with_capacity(3)
            .width(Length::Fill)
            .height(Length::Fill)
            .push(top_bar)
            .push(video_slot)
            .push(bottom_bar)
            .into()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_play"])]
async fn main() -> Result<()> {
    let config = Config::take_from_startup_handle();
    log::info!("camellia_play starting; initial_url={}", config.url);
    winit_fuchsia_runtime::bootstrap().await?;
    let settings = Settings::default().size(Size::new(960.0, 620.0));
    cosmic::app::run::<PlayApp>(settings, config.url)?;
    winit_fuchsia_runtime::shell::remove_child_viewport(VIDEO_VIEWPORT_NAME);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_timestamps_with_and_without_hours() {
        assert_eq!(format_time(0), "00:00");
        assert_eq!(format_time(4_500_000_000), "00:04");
        assert_eq!(format_time(65_000_000_000), "01:05");
        assert_eq!(format_time(3_661_000_000_000), "1:01:01");
        assert_eq!(format_time(-500), "00:00");
    }

    #[test]
    fn timeline_advances_only_while_playing_and_clamps_to_duration() {
        let playing = Timeline {
            subject_time: 1_000_000_000,
            reference_time: 10_000_000_000,
            subject_delta: 1,
            reference_delta: 1,
        };
        assert!(playing.is_playing());
        assert_eq!(playing.position_ns(13_000_000_000, 10_000_000_000), 4_000_000_000);
        assert_eq!(playing.position_ns(50_000_000_000, 10_000_000_000), 10_000_000_000);

        let paused = Timeline { subject_delta: 0, ..playing };
        assert!(!paused.is_playing());
        assert_eq!(paused.position_ns(50_000_000_000, 10_000_000_000), 1_000_000_000);
    }

    #[test]
    fn labels_sample_local_paths_and_urls() {
        assert_eq!(display_label_for_path(SAMPLE_VIDEO_PATH), "Sample video");
        assert_eq!(display_label_for_path("/media/videos/holiday.mp4"), "holiday.mp4");
        assert_eq!(display_label_for_url("https://example.com/media/clip.mp4?token=1"), "clip.mp4");
        assert!(is_http_url("https://example.com/a.mp4"));
        assert!(!is_http_url("/pkg/data/sample.mp4"));
    }

    /// N6: every language says what an error is about.
    #[test]
    fn errors_name_the_file_in_every_language() {
        for tag in ["en", "de", "el", "es", "fr", "it", "nl", "pl", "pt", "ro", "sv"] {
            l10n::CATALOGUE.select(&[tag.to_string()]);
            for text in [
                fl!("cannot-play", name = "a.mp4"),
                fl!("cannot-download", name = "a.mp4"),
                fl!("too-large", name = "a.mp4", limit = "128 MiB"),
            ] {
                assert!(text.contains("a.mp4"), "{tag}: {text}");
            }
        }
        l10n::CATALOGUE.select(&["en".to_string()]);
    }
}
