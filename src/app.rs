#[cfg(feature = "video")]
use crate::folder::is_supported_video_path;
use crate::folder::{
    FolderIndex, SUPPORTED_IMAGE_EXTENSIONS, SUPPORTED_VIDEO_EXTENSIONS, step_index,
};
use crate::history::ViewHistory;
use crate::media::{DecodeManager, DecodedMedia, MediaContent, rotate_color_image};
use crate::pano::{self, PanoCamera};
use crate::state::{
    AppState, DualFisheyeParams, GreyShade, ProjectionMode, ScaleFilter, SortOrder,
    StartupWindowMode, WrapBehavior,
};
#[cfg(feature = "video")]
use crate::video::{
    AbLoopTransition, PlaybackSnapshot, VideoBackend, ffmpeg_backend::FfmpegVideoBackend,
    format_timestamp,
};
#[cfg(feature = "video")]
use crate::video_ui::VideoUiState;
use crate::viewport;
use eframe::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, Frame, Key, Order, PointerButton, Pos2,
    RichText, Sense, Stroke, TextureHandle, Vec2, ViewportCommand,
};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

struct ActiveMedia {
    path: PathBuf,
    media: DecodedMedia,
    applied_rotation: u8,
    filter: ScaleFilter,
    texture: Option<TextureHandle>,
    rotated_static_cache: Option<(u8, ColorImage)>,
    anim_frame_idx: usize,
    anim_next_at: Instant,
}

#[cfg(feature = "video")]
struct ActiveVideoSession {
    path: PathBuf,
    texture: Option<TextureHandle>,
    filter: ScaleFilter,
    snapshot: PlaybackSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PanoRenderKey {
    path: PathBuf,
    frame_idx: usize,
    applied_rotation: u8,
    mode: ProjectionMode,
    dual_params: DualFisheyeParams,
    yaw_bits: u32,
    pitch_bits: u32,
    fov_bits: u32,
    out_size: [usize; 2],
    is_half_res: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoticeKind {
    Info,
    KeyHint,
}

pub struct ViewAlphaApp {
    egui_ctx: egui::Context,
    enable_builtin_video: bool,
    state: AppState,
    folder: FolderIndex,
    history: ViewHistory,
    decoder: DecodeManager,
    active_path: Option<PathBuf>,
    active_media: Option<ActiveMedia>,
    #[cfg(feature = "video")]
    video_backend: Option<Box<dyn VideoBackend>>,
    #[cfg(feature = "video")]
    active_video: Option<ActiveVideoSession>,
    #[cfg(feature = "video")]
    video_ui: VideoUiState,
    loading_since: Option<Instant>,
    error_message: Option<String>,
    zoom: f32,
    pan: Vec2,
    pano_camera: PanoCamera,
    pano_last_render: Option<PanoRenderKey>,
    pano_needs_refine: bool,
    pano_last_interaction: Instant,
    pano_interacting_this_frame: bool,
    toast_notice: Option<(NoticeKind, String, Instant)>,
    startup_window_passes_left: u8,
    last_observed_fullscreen: Option<bool>,
    is_fullscreen: bool,
    show_overlay: bool,
    last_title: String,
    last_canvas_max_px: u32,
    last_canvas_size_px: [u32; 2],
}

impl ViewAlphaApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        initial_target: Option<PathBuf>,
        state: AppState,
        enable_builtin_video: bool,
    ) -> Self {
        let egui_ctx = cc.egui_ctx.clone();
        let decoder = DecodeManager::new(egui_ctx.clone());
        let startup_mode = state.settings.startup_window_mode;
        let startup_window_passes_left = match startup_mode {
            StartupWindowMode::Normal => 0,
            StartupWindowMode::Maximized | StartupWindowMode::Fullscreen => 3,
        };
        let is_fullscreen = startup_mode == StartupWindowMode::Fullscreen;

        #[cfg(feature = "video")]
        let video_backend: Option<Box<dyn VideoBackend>> = if enable_builtin_video {
            Some(Box::new(FfmpegVideoBackend::new(
                egui_ctx.clone(),
                state.settings.video_volume(),
                state.settings.video_muted,
                state.settings.video_loop_at_end,
            )))
        } else {
            None
        };

        let mut app = Self {
            egui_ctx: egui_ctx.clone(),
            enable_builtin_video,
            state,
            folder: FolderIndex::empty(PathBuf::new()),
            history: ViewHistory::default(),
            decoder,
            active_path: None,
            active_media: None,
            #[cfg(feature = "video")]
            video_backend,
            #[cfg(feature = "video")]
            active_video: None,
            #[cfg(feature = "video")]
            video_ui: VideoUiState::default(),
            loading_since: None,
            error_message: None,
            zoom: 1.0,
            pan: Vec2::ZERO,
            pano_camera: PanoCamera::default(),
            pano_last_render: None,
            pano_needs_refine: false,
            pano_last_interaction: Instant::now(),
            pano_interacting_this_frame: false,
            toast_notice: None,
            startup_window_passes_left,
            last_observed_fullscreen: None,
            is_fullscreen,
            show_overlay: false,
            last_title: String::new(),
            last_canvas_max_px: 1600,
            last_canvas_size_px: [1280, 800],
        };

        if let Some(target) = initial_target {
            app.open_target(&target, true);
        }
        app.sync_window_title(&egui_ctx);
        app
    }

    fn open_target(&mut self, target: &Path, record_history: bool) {
        if target.is_dir() {
            match FolderIndex::scan(
                target,
                self.state.settings.sort_order,
                self.state.settings.include_videos_in_folder,
            ) {
                Ok(index) => {
                    self.folder = index;
                    if let Some(first) = self.folder.entries.first().cloned() {
                        self.open_image_with_current_folder(first, record_history);
                    } else {
                        self.active_path = None;
                        self.active_media = None;
                        self.loading_since = None;
                        self.error_message =
                            Some(format!("No supported media found in {}", target.display()));
                    }
                }
                Err(err) => {
                    self.error_message =
                        Some(format!("Failed to read folder {}: {err}", target.display()));
                }
            }
            return;
        }

        if let Some(parent) = parent_dir_for_target(target)
            && parent != self.folder.dir
        {
            self.rescan_folder(parent);
        }
        self.open_image_with_current_folder(target.to_path_buf(), record_history);
    }

    fn rescan_folder(&mut self, dir: &Path) {
        self.folder = FolderIndex::scan(
            dir,
            self.state.settings.sort_order,
            self.state.settings.include_videos_in_folder,
        )
        .unwrap_or_else(|_| FolderIndex::empty(dir.to_path_buf()));
    }

    fn is_builtin_video_active(&self) -> bool {
        #[cfg(feature = "video")]
        {
            self.active_video.is_some()
        }
        #[cfg(not(feature = "video"))]
        {
            false
        }
    }

    fn stop_active_video(&mut self) {
        #[cfg(feature = "video")]
        {
            if let Some(backend) = self.video_backend.as_mut() {
                backend.close();
            }
            self.active_video = None;
        }
    }

    #[cfg(feature = "video")]
    fn try_open_builtin_video(&mut self, path: &Path) -> bool {
        if !self.enable_builtin_video || !is_supported_video_path(path) {
            return false;
        }
        let Some(backend) = self.video_backend.as_mut() else {
            return false;
        };
        backend.set_volume(self.state.settings.video_volume());
        backend.set_muted(self.state.settings.video_muted);
        backend.set_loop_at_end(self.state.settings.video_loop_at_end);
        match backend.open(path, 0.0) {
            Ok(()) => {
                let polled = backend.poll();
                self.active_video = Some(ActiveVideoSession {
                    path: path.to_path_buf(),
                    texture: None,
                    filter: self.state.settings.scale_filter,
                    snapshot: polled.snapshot,
                });
                self.video_ui.on_video_opened();
                self.active_media = None;
                self.loading_since = Some(Instant::now());
                true
            }
            Err(err) => {
                self.set_launch_notice(err);
                false
            }
        }
    }

    fn open_image_with_current_folder(&mut self, path: PathBuf, record_history: bool) {
        if let Some(parent) = parent_dir_for_target(&path)
            && self.folder.dir != parent
        {
            self.rescan_folder(parent);
        }

        if record_history {
            self.history.visit(path.clone());
        }

        self.stop_active_video();
        self.active_path = Some(path.clone());
        self.error_message = None;
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
        self.pano_camera.reset();
        self.pano_last_render = None;
        self.pano_needs_refine = false;

        let neighbors = self.neighbor_paths(&path);
        let svg_dim = self.last_canvas_max_px.max(1600);

        #[cfg(feature = "video")]
        if self.try_open_builtin_video(&path) {
            // Still warm image neighbors in background for snappy flipping
            let image_neighbors: Vec<PathBuf> = neighbors
                .into_iter()
                .filter(|p| !is_supported_video_path(p))
                .collect();
            if let Some(first_img) = image_neighbors.first() {
                self.decoder
                    .request(first_img, &image_neighbors[1..], svg_dim);
            }
            return;
        }

        if let Some(cached) = self.decoder.get_cached(&path, svg_dim) {
            self.loading_since = None;
            let ctx = self.egui_ctx.clone();
            self.install_decoded_media_with_ctx(&ctx, path.clone(), cached);
            self.decoder.request(&path, &neighbors, svg_dim);
        } else {
            self.active_media = None;
            self.loading_since = Some(Instant::now());
            self.decoder.request(&path, &neighbors, svg_dim);
        }
    }

    fn neighbor_paths(&self, active: &Path) -> Vec<PathBuf> {
        let Some(idx) = self.folder.index_of(active) else {
            return Vec::new();
        };
        let len = self.folder.entries.len();
        let mut neighbors = Vec::with_capacity(2);
        if let Some(next) = step_index(idx, 1, len, self.state.settings.wrap_behavior) {
            neighbors.push(self.folder.entries[next].clone());
        }
        if let Some(prev) = step_index(idx, -1, len, self.state.settings.wrap_behavior) {
            neighbors.push(self.folder.entries[prev].clone());
        }
        neighbors
    }

    fn step_folder(&mut self, delta: isize) {
        let Some(active) = self.active_path.clone() else {
            return;
        };
        if let Some(parent) = parent_dir_for_target(&active)
            && self.folder.dir != parent
        {
            self.rescan_folder(parent);
        }
        let Some(current_idx) = self.folder.index_of(&active) else {
            if let Some(first) = self.folder.entries.first().cloned() {
                self.open_image_with_current_folder(first, true);
            }
            return;
        };

        if let Some(next_idx) = step_index(
            current_idx,
            delta,
            self.folder.entries.len(),
            self.state.settings.wrap_behavior,
        ) {
            let next_path = self.folder.entries[next_idx].clone();
            self.open_image_with_current_folder(next_path, true);
        }
    }

    fn step_history_back(&mut self) {
        if let Some(prev_path) = self.history.back_existing() {
            self.open_image_with_current_folder(prev_path, false);
        }
    }

    fn step_history_forward(&mut self) {
        if let Some(next_path) = self.history.forward_existing() {
            self.open_image_with_current_folder(next_path, false);
        }
    }

    fn rotate_active(&mut self, delta_quarter_turns: i8) {
        let Some(path) = self.active_path.clone() else {
            return;
        };
        let new_rot = self.state.rotate_by(&path, delta_quarter_turns);
        let _ = self.state.save_default();
        let in_360 = self.current_projection().is_360();

        let Some(active) = self.active_media.as_mut() else {
            return;
        };
        if active.path != path {
            return;
        }
        active.applied_rotation = new_rot;
        active.rotated_static_cache = None;
        self.pano_last_render = None;

        if !in_360 {
            Self::upload_active_frame(
                active,
                &self.egui_ctx,
                new_rot,
                self.state.settings.scale_filter,
            );
            self.zoom = 1.0;
            self.pan = Vec2::ZERO;
        }
    }

    fn effective_projection_for(&self, active: &ActiveMedia) -> ProjectionMode {
        if active.texture.is_none() {
            return ProjectionMode::Flat2D;
        }
        if let Some(override_mode) = self.state.projection_override_for(&active.path) {
            return override_mode;
        }
        if !active.media.is_video
            && self.state.settings.auto_enter_360
            && let Some(detected) = active.media.detected_pano
        {
            return detected.kind.into_projection();
        }
        ProjectionMode::Flat2D
    }

    fn current_projection(&self) -> ProjectionMode {
        self.active_media
            .as_ref()
            .map_or(ProjectionMode::Flat2D, |a| self.effective_projection_for(a))
    }

    fn set_active_projection(&mut self, target: ProjectionMode) {
        let Some(active) = self.active_media.as_ref() else {
            return;
        };
        if active.texture.is_none() {
            return;
        }
        let path = active.path.clone();
        let auto_default = if !active.media.is_video && self.state.settings.auto_enter_360 {
            active.media.detected_pano.map(|d| d.kind.into_projection())
        } else {
            None
        }
        .unwrap_or(ProjectionMode::Flat2D);

        if target == auto_default {
            self.state.set_projection_override(&path, None);
        } else {
            self.state.set_projection_override(&path, Some(target));
        }
        let _ = self.state.save_default();

        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
        self.pano_camera.reset();
        self.pano_last_render = None;
        self.pano_needs_refine = false;

        if !target.is_360()
            && let Some(active_mut) = self.active_media.as_mut()
        {
            let rot = active_mut.applied_rotation;
            Self::upload_active_frame(
                active_mut,
                &self.egui_ctx,
                rot,
                self.state.settings.scale_filter,
            );
        }
    }

    fn toggle_360_view(&mut self) {
        let Some(active) = self.active_media.as_ref() else {
            return;
        };
        if active.texture.is_none() {
            return;
        }
        let current = self.effective_projection_for(active);
        let next = if current.is_360() {
            ProjectionMode::Flat2D
        } else {
            active
                .media
                .detected_pano
                .map(|d| d.kind.into_projection())
                .unwrap_or(ProjectionMode::Equirectangular)
        };
        self.set_active_projection(next);
    }

    fn cycle_projection_mode(&mut self) {
        let current = self.current_projection();
        let next = match current {
            ProjectionMode::Flat2D => ProjectionMode::Equirectangular,
            ProjectionMode::Equirectangular => ProjectionMode::DualFisheye,
            ProjectionMode::DualFisheye => ProjectionMode::Flat2D,
        };
        self.set_active_projection(next);
    }

    fn launch_active_video(&mut self) {
        #[allow(unused_mut)]
        let mut video_path: Option<PathBuf> = self
            .active_media
            .as_ref()
            .filter(|a| a.media.is_video)
            .map(|a| a.path.clone());

        #[cfg(feature = "video")]
        if video_path.is_none()
            && let Some(session) = self.active_video.as_ref()
        {
            video_path = Some(session.path.clone());
            if let Some(backend) = self.video_backend.as_mut() {
                backend.set_paused(true);
            }
        }

        let Some(path) = video_path else {
            return;
        };
        let configured = self.state.settings.external_video_player.trim().to_owned();
        let cmd_str = if configured.is_empty() {
            "vlc".to_owned()
        } else {
            configured
        };

        let mut parts = cmd_str.split_whitespace();
        let Some(program) = parts.next() else {
            return;
        };
        let extra_args: Vec<&str> = parts.collect();

        match spawn_detached(program, &extra_args, &path) {
            Ok(()) => {
                self.set_launch_notice(format!("Launched in {program}"));
            }
            Err(err)
                if err.kind() == io::ErrorKind::NotFound
                    && cfg!(target_os = "linux")
                    && program == "vlc" =>
            {
                match spawn_detached("xdg-open", &[], &path) {
                    Ok(()) => {
                        self.set_launch_notice("vlc not found — opened with xdg-open".to_owned());
                    }
                    Err(_) => {
                        self.set_launch_notice(
                            "Could not launch 'vlc' (not found — configure Video Player in Settings)"
                                .to_owned(),
                        );
                    }
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                self.set_launch_notice(format!(
                    "Player '{program}' not found — update Video Player in Settings"
                ));
            }
            Err(err) => {
                self.set_launch_notice(format!("Failed to launch '{program}': {err}"));
            }
        }
    }

    #[cfg(feature = "video")]
    fn poll_active_video(&mut self, ctx: &egui::Context) {
        let (Some(backend), Some(session)) =
            (self.video_backend.as_mut(), self.active_video.as_mut())
        else {
            return;
        };
        let polled = backend.poll();
        session.snapshot = polled.snapshot;
        if let Some(frame) = polled.frame {
            self.loading_since = None;
            let filter = self.state.settings.scale_filter;
            session.filter = filter;
            if let Some(tex) = session.texture.as_mut() {
                tex.set(frame, filter.texture_options());
            } else {
                session.texture = Some(ctx.load_texture(
                    format!("viewalpha-video:{}", session.path.display()),
                    frame,
                    filter.texture_options(),
                ));
            }
        }
        if let Some(delay) = polled.next_repaint_in {
            ctx.request_repaint_after(delay);
        }
    }

    #[cfg(feature = "video")]
    fn toggle_video_pause(&mut self) {
        let (Some(backend), Some(session)) =
            (self.video_backend.as_mut(), self.active_video.as_mut())
        else {
            return;
        };
        let next_paused = !session.snapshot.paused;
        backend.set_paused(next_paused);
        session.snapshot.paused = next_paused;
        self.video_ui
            .show_brief_readout(if next_paused { "Paused" } else { "Playing" });
    }

    #[cfg(feature = "video")]
    fn toggle_video_mute(&mut self) {
        let (Some(backend), Some(session)) =
            (self.video_backend.as_mut(), self.active_video.as_mut())
        else {
            return;
        };
        let next_muted = !session.snapshot.muted;
        backend.set_muted(next_muted);
        session.snapshot.muted = next_muted;
        self.state.settings.video_muted = next_muted;
        let _ = self.state.save_default();
        self.video_ui
            .show_brief_readout(if next_muted { "Muted" } else { "Unmuted" });
    }

    #[cfg(feature = "video")]
    fn clear_video_ab_loop(&mut self) {
        let (Some(backend), Some(session)) =
            (self.video_backend.as_mut(), self.active_video.as_mut())
        else {
            return;
        };
        if session.snapshot.ab_loop.clear() {
            backend.set_ab_loop(session.snapshot.ab_loop);
            self.video_ui.show_brief_readout("Loop cleared");
        }
    }

    #[cfg(feature = "video")]
    fn trigger_video_ab_hold(&mut self, timestamp: f64) {
        let (Some(backend), Some(session)) =
            (self.video_backend.as_mut(), self.active_video.as_mut())
        else {
            return;
        };
        let duration = session.snapshot.duration;
        let transition = session.snapshot.ab_loop.press_hold(timestamp, duration);
        backend.set_ab_loop(session.snapshot.ab_loop);
        match transition {
            AbLoopTransition::DroppedA(a) => {
                self.video_ui
                    .show_brief_readout(format!("Marker A {}", format_timestamp(a)));
            }
            AbLoopTransition::StartedLoop { a, b } => {
                self.video_ui.show_brief_readout(format!(
                    "Loop A–B {} – {}",
                    format_timestamp(a),
                    format_timestamp(b)
                ));
            }
            AbLoopTransition::Cleared => {
                self.video_ui.show_brief_readout("Loop cleared");
            }
        }
    }

    #[cfg(feature = "video")]
    fn apply_video_actions(&mut self, actions: crate::video_ui::VideoActions) {
        if actions.toggle_pause {
            self.toggle_video_pause();
        }
        if actions.toggle_mute {
            self.toggle_video_mute();
        }
        if let Some(vol) = actions.set_volume
            && let (Some(backend), Some(session)) =
                (self.video_backend.as_mut(), self.active_video.as_mut())
        {
            let clamped = vol.clamp(0.0, 1.0);
            backend.set_volume(clamped);
            session.snapshot.volume = clamped;
            if session.snapshot.muted && clamped > 0.01 {
                backend.set_muted(false);
                session.snapshot.muted = false;
                self.state.settings.video_muted = false;
            }
            let prev_pct = self.state.settings.video_volume_pct;
            self.state.settings.set_video_volume(clamped);
            if self.state.settings.video_volume_pct != prev_pct {
                let _ = self.state.save_default();
            }
        }
        if let Some((pos, scrubbing)) = actions.seek
            && let (Some(backend), Some(session)) =
                (self.video_backend.as_mut(), self.active_video.as_mut())
        {
            backend.seek(pos, scrubbing);
            session.snapshot.position = pos;
        }
        if actions.reset_speed
            && let (Some(backend), Some(session)) =
                (self.video_backend.as_mut(), self.active_video.as_mut())
        {
            backend.set_speed(1.0);
            session.snapshot.speed = 1.0;
            self.video_ui.show_brief_readout("Speed 1.00x");
        } else if let Some(speed) = actions.set_speed
            && let (Some(backend), Some(session)) =
                (self.video_backend.as_mut(), self.active_video.as_mut())
        {
            backend.set_speed(speed);
            session.snapshot.speed = speed;
        }
        if let Some(ts) = actions.ab_hold_at {
            self.trigger_video_ab_hold(ts);
        }
    }

    fn set_launch_notice(&mut self, msg: String) {
        self.toast_notice = Some((NoticeKind::Info, msg, Instant::now()));
    }

    fn show_key_hint(&mut self, ctx: &egui::Context) {
        let video_active = self.is_builtin_video_active();
        let msg = match (self.is_fullscreen, video_active) {
            (true, true) => {
                "Space - Play/Pause  ·  ESC / Enter - Exit full screen  ·  Backspace - Close app  ·  / - Settings  ·  ← → View media"
            }
            (false, true) => {
                "Space - Play/Pause  ·  Enter - Full screen  ·  Backspace - Close app  ·  / - Settings  ·  ← → View media"
            }
            (true, false) => {
                "ESC / Enter - Exit full screen  ·  Backspace - Close app  ·  / - Settings  ·  ← → View images"
            }
            (false, false) => {
                "Enter - Full screen  ·  Backspace - Close app  ·  / - Settings  ·  ← → View images"
            }
        };
        self.toast_notice = Some((NoticeKind::KeyHint, msg.to_owned(), Instant::now()));
        ctx.request_repaint();
    }

    fn clear_key_hint(&mut self) {
        if matches!(self.toast_notice, Some((NoticeKind::KeyHint, _, _))) {
            self.toast_notice = None;
        }
    }

    fn install_decoded_media_with_ctx(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        decoded: DecodedMedia,
    ) {
        let rot = self.state.rotation_for(&path);
        let filter = self.state.settings.scale_filter;
        let texture = decoded.content.first_frame().map(|first| {
            let rotated = rotate_color_image(first, rot);
            ctx.load_texture(
                format!("viewalpha:{}", path.display()),
                rotated,
                filter.texture_options(),
            )
        });
        let next_delay = match &*decoded.content {
            MediaContent::Animated { frames } => frames[0].delay,
            MediaContent::Static(_) | MediaContent::VideoPreview { .. } => {
                Duration::from_secs(3600)
            }
        };
        self.active_media = Some(ActiveMedia {
            path,
            media: decoded,
            applied_rotation: rot,
            filter,
            texture,
            rotated_static_cache: None,
            anim_frame_idx: 0,
            anim_next_at: Instant::now() + next_delay,
        });
        self.pano_camera.reset();
        self.pano_last_render = None;
        self.pano_needs_refine = false;
        self.loading_since = None;
        self.error_message = None;
    }

    fn upload_active_frame(
        active: &mut ActiveMedia,
        ctx: &egui::Context,
        rotation: u8,
        filter: ScaleFilter,
    ) {
        let Some(base_frame) = frame_at(&active.media.content, active.anim_frame_idx) else {
            active.texture = None;
            return;
        };
        let rotated = rotate_color_image(base_frame, rotation);
        active.texture = Some(ctx.load_texture(
            format!("viewalpha:{}", active.path.display()),
            rotated,
            filter.texture_options(),
        ));
        active.applied_rotation = rotation;
        active.filter = filter;
    }

    fn sync_pano_texture(&mut self, ctx: &egui::Context) {
        let mode = self.current_projection();
        if !mode.is_360() {
            if self.pano_last_render.take().is_some()
                && let Some(active) = self.active_media.as_mut()
            {
                let rot = active.applied_rotation;
                Self::upload_active_frame(active, ctx, rot, self.state.settings.scale_filter);
            }
            return;
        }

        let Some(active) = self.active_media.as_mut() else {
            return;
        };
        let dual_params = self.state.dual_fisheye_for(&active.path);

        let full_size = pano_target_size(self.last_canvas_size_px, false);
        let half_size = pano_target_size(self.last_canvas_size_px, true);

        let use_half = if self.pano_interacting_this_frame {
            self.pano_needs_refine = true;
            self.pano_last_interaction = Instant::now();
            true
        } else if self.pano_needs_refine {
            if self.pano_last_interaction.elapsed() >= Duration::from_millis(90) {
                self.pano_needs_refine = false;
                false
            } else {
                ctx.request_repaint_after(Duration::from_millis(95));
                true
            }
        } else {
            false
        };

        let out_size = if use_half { half_size } else { full_size };
        let key = PanoRenderKey {
            path: active.path.clone(),
            frame_idx: active.anim_frame_idx,
            applied_rotation: active.applied_rotation,
            mode,
            dual_params,
            yaw_bits: self.pano_camera.yaw_rad.to_bits(),
            pitch_bits: self.pano_camera.pitch_rad.to_bits(),
            fov_bits: self.pano_camera.fov_deg.to_bits(),
            out_size,
            is_half_res: use_half,
        };

        if self.pano_last_render.as_ref() == Some(&key) {
            return;
        }

        let filter = self.state.settings.scale_filter;
        let rendered = {
            let Some(src) = active.source_for_projection() else {
                return;
            };
            pano::render_pano_view(src, mode, self.pano_camera, dual_params, out_size)
        };

        if let Some(tex) = active.texture.as_mut() {
            tex.set(rendered, filter.texture_options());
        } else {
            active.texture = Some(ctx.load_texture(
                format!("viewalpha:{}", active.path.display()),
                rendered,
                filter.texture_options(),
            ));
        }
        active.filter = filter;
        self.pano_last_render = Some(key);
    }

    fn poll_decoder_and_animations(&mut self, ctx: &egui::Context) {
        let active_gen = self.decoder.current_generation();
        let results = self.decoder.poll_results();
        for msg in results {
            if msg.generation == active_gen
                && msg.is_active
                && self.active_path.as_ref() == Some(&msg.path)
            {
                match msg.result {
                    Ok(decoded) => {
                        self.install_decoded_media_with_ctx(ctx, msg.path, decoded);
                    }
                    Err(err) => {
                        self.active_media = None;
                        self.loading_since = None;
                        self.error_message = Some(err);
                    }
                }
            }
        }

        if let Some(active_path) = self.active_path.clone() {
            let needs_initial_install = self
                .active_media
                .as_ref()
                .is_none_or(|media| media.path != active_path)
                && self.loading_since.is_none()
                && self.error_message.is_none();

            if needs_initial_install {
                let svg_dim = self.last_canvas_max_px.max(1600);
                if let Some(cached) = self.decoder.get_cached(&active_path, svg_dim) {
                    self.install_decoded_media_with_ctx(ctx, active_path, cached);
                }
            } else if let Some(active) = self.active_media.as_ref()
                && let Some(rendered_dim) = active.media.svg_render_dim
            {
                let desired = self.last_canvas_max_px.clamp(1600, 4096);
                if rendered_dim + 256 < desired && rendered_dim < 4096 {
                    let neighbors = self.neighbor_paths(&active_path);
                    self.decoder.request(&active_path, &neighbors, desired);
                }
            }
        }

        let in_360 = self.current_projection().is_360();
        if let Some(active) = self.active_media.as_mut()
            && let MediaContent::Animated { frames } = &*active.media.content
            && frames.len() > 1
        {
            let now = Instant::now();
            if now >= active.anim_next_at {
                active.anim_frame_idx = (active.anim_frame_idx + 1) % frames.len();
                active.rotated_static_cache = None;
                let delay = frames[active.anim_frame_idx].delay;
                if !in_360 {
                    let frame = &frames[active.anim_frame_idx];
                    let rotated = rotate_color_image(&frame.image, active.applied_rotation);
                    if let Some(tex) = active.texture.as_mut() {
                        tex.set(rotated, active.filter.texture_options());
                    }
                }
                active.anim_next_at = now + delay;
                ctx.request_repaint_after(delay);
            } else {
                ctx.request_repaint_after(active.anim_next_at.saturating_duration_since(now));
            }
        }
    }

    fn pick_file_dialog(&mut self) {
        let mut all_media: Vec<&str> =
            Vec::with_capacity(SUPPORTED_IMAGE_EXTENSIONS.len() + SUPPORTED_VIDEO_EXTENSIONS.len());
        all_media.extend_from_slice(SUPPORTED_IMAGE_EXTENSIONS);
        all_media.extend_from_slice(SUPPORTED_VIDEO_EXTENSIONS);

        let picked = rfd::FileDialog::new()
            .add_filter("Supported Media", &all_media)
            .add_filter("Supported Images", SUPPORTED_IMAGE_EXTENSIONS)
            .add_filter("Videos", SUPPORTED_VIDEO_EXTENSIONS)
            .add_filter("All Files", &["*"])
            .pick_file();
        if let Some(path) = picked {
            self.open_target(&path, true);
        }
    }

    fn pick_folder_dialog(&mut self) {
        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
            self.open_target(&dir, true);
        }
    }

    fn set_fullscreen(&mut self, ctx: &egui::Context, fullscreen: bool) {
        self.is_fullscreen = fullscreen;
        self.startup_window_passes_left = 0;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(fullscreen));
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.set_fullscreen(ctx, !self.is_fullscreen);
    }

    fn sync_fullscreen_state(&mut self, ctx: &egui::Context) {
        let observed = ctx.input(|i| i.viewport().fullscreen);
        if observed != self.last_observed_fullscreen {
            self.last_observed_fullscreen = observed;
            if let Some(fs) = observed
                && self.startup_window_passes_left == 0
            {
                self.is_fullscreen = fs;
            }
        }
    }

    fn sync_window_title(&mut self, ctx: &egui::Context) {
        let title = match &self.active_path {
            Some(path) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                if let Some(idx) = self.folder.index_of(path) {
                    format!(
                        "ViewAlpha — {name} ({}/{})",
                        idx + 1,
                        self.folder.entries.len()
                    )
                } else {
                    format!("ViewAlpha — {name}")
                }
            }
            None => "ViewAlpha".to_owned(),
        };

        if title != self.last_title {
            self.last_title = title.clone();
            ctx.send_viewport_cmd(ViewportCommand::Title(title));
        }
    }

    fn handle_inputs(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        if let Some(first_dropped) = dropped.into_iter().next() {
            self.open_target(&first_dropped, true);
        }

        if ctx.egui_wants_keyboard_input() {
            return;
        }

        let esc_active = self.show_overlay || self.is_fullscreen;
        let video_active = self.is_builtin_video_active();
        let (
            left,
            right,
            up,
            down,
            rotate_cw,
            rotate_ccw,
            toggle_fs,
            esc,
            close_app,
            open_file,
            toggle_overlay,
            reset_view,
            toggle_360,
            cycle_360,
            launch_video,
            space_pause,
            mute_key,
            clear_loop_key,
            unused_key,
        ) = ctx.input(|i| {
            let cmd = i.modifiers.command || i.modifiers.ctrl;
            let shift = i.modifiers.shift;
            let unused_key = i.events.iter().any(|ev| {
                matches!(
                    ev,
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if !modifiers.alt
                        && !modifiers.ctrl
                        && !modifiers.command
                        && !is_bound_plain_key(*key, modifiers.shift, esc_active, video_active)
                )
            });
            (
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::R) && !shift && !cmd,
                i.key_pressed(Key::R) && shift && !cmd,
                i.key_pressed(Key::F11)
                    || (i.key_pressed(Key::F) && !cmd)
                    || (i.key_pressed(Key::Enter) && !cmd),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Backspace) && !cmd,
                i.key_pressed(Key::O),
                (i.key_pressed(Key::I)
                    || i.key_pressed(Key::Comma)
                    || i.key_pressed(Key::S)
                    || i.key_pressed(Key::Slash)
                    || i.key_pressed(Key::Questionmark))
                    && !cmd,
                i.key_pressed(Key::Num0),
                i.key_pressed(Key::Num3) && !shift && !cmd,
                i.key_pressed(Key::Num3) && shift && !cmd,
                i.key_pressed(Key::V) && !shift && !cmd,
                video_active && i.key_pressed(Key::Space) && !cmd,
                video_active && i.key_pressed(Key::M) && !shift && !cmd,
                video_active && i.key_pressed(Key::L) && !shift && !cmd,
                unused_key,
            )
        });

        if close_app {
            self.stop_active_video();
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }

        let mut handled_action = false;
        if esc {
            if self.show_overlay {
                self.show_overlay = false;
                handled_action = true;
            } else if self.is_fullscreen {
                self.set_fullscreen(ctx, false);
                handled_action = true;
            }
        }
        if toggle_fs {
            self.toggle_fullscreen(ctx);
            handled_action = true;
        }
        if toggle_overlay {
            self.show_overlay = !self.show_overlay;
            handled_action = true;
        }
        if open_file {
            self.pick_file_dialog();
            handled_action = true;
        }
        if left {
            self.step_folder(-1);
            handled_action = true;
        } else if right {
            self.step_folder(1);
            handled_action = true;
        }
        if up {
            self.step_history_back();
            handled_action = true;
        } else if down {
            self.step_history_forward();
            handled_action = true;
        }
        if rotate_cw {
            self.rotate_active(1);
            handled_action = true;
        } else if rotate_ccw {
            self.rotate_active(-1);
            handled_action = true;
        }
        if toggle_360 {
            self.toggle_360_view();
            handled_action = true;
        } else if cycle_360 {
            self.cycle_projection_mode();
            handled_action = true;
        }
        if launch_video {
            self.launch_active_video();
            handled_action = true;
        }
        #[cfg(feature = "video")]
        {
            if space_pause {
                self.toggle_video_pause();
                handled_action = true;
            }
            if mute_key {
                self.toggle_video_mute();
                handled_action = true;
            }
            if clear_loop_key {
                self.clear_video_ab_loop();
                handled_action = true;
            }
        }
        #[cfg(not(feature = "video"))]
        {
            let _ = (space_pause, mute_key, clear_loop_key);
        }
        if reset_view {
            if self.current_projection().is_360() {
                self.pano_camera.reset();
            } else {
                self.zoom = 1.0;
                self.pan = Vec2::ZERO;
            }
            handled_action = true;
        }

        if handled_action {
            self.clear_key_hint();
        } else if unused_key && !self.show_overlay {
            self.show_key_hint(ctx);
        }
    }

    fn draw_canvas_pills(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active_media.as_ref() else {
            return;
        };
        let is_video = active.media.is_video;
        let has_texture = active.texture.is_some();
        let has_likely_360 = active.media.detected_pano.is_some();
        let mode = self.effective_projection_for(active);

        let show_video_pill = is_video;
        let show_360_pill = has_texture && (mode.is_360() || has_likely_360);
        if !show_video_pill && !show_360_pill {
            return;
        }

        let mut want_launch_video = false;
        let mut want_toggle_360 = false;

        egui::Area::new(egui::Id::unique("viewalpha_canvas_pills"))
            .anchor(Align2::CENTER_BOTTOM, egui::vec2(0.0, -20.0))
            .order(Order::Middle)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(Color32::from_black_alpha(180))
                    .stroke(Stroke::new(1.0, Color32::from_white_alpha(45)))
                    .corner_radius(CornerRadius::same(18))
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if show_video_pill {
                                let btn = egui::Button::new(
                                    RichText::new("Press V to launch video")
                                        .color(Color32::WHITE)
                                        .size(13.5),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE);
                                if ui.add(btn).clicked() {
                                    want_launch_video = true;
                                }
                            }
                            if show_video_pill && show_360_pill {
                                ui.label(RichText::new("·").color(Color32::GRAY));
                            }
                            if show_360_pill {
                                let label = if mode.is_360() {
                                    "360° view · Drag to look · Wheel zoom · Press 3 for 2D"
                                } else if is_video {
                                    "Press 3 for 360° preview"
                                } else {
                                    "Press 3 for 360° view"
                                };
                                let btn = egui::Button::new(
                                    RichText::new(label).color(Color32::WHITE).size(13.5),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE);
                                if ui.add(btn).clicked() {
                                    want_toggle_360 = true;
                                }
                            }
                        });
                    });
            });

        if want_launch_video {
            self.launch_active_video();
        }
        if want_toggle_360 {
            self.toggle_360_view();
        }
    }

    fn draw_toast_notice(&mut self, ctx: &egui::Context) {
        let Some((_, msg, at)) = self.toast_notice.as_ref() else {
            return;
        };
        let elapsed = at.elapsed();
        if elapsed >= Duration::from_secs(4) {
            self.toast_notice = None;
            return;
        }
        let remaining = Duration::from_secs(4).saturating_sub(elapsed);
        ctx.request_repaint_after(remaining);

        let text = msg.clone();
        egui::Area::new(egui::Id::unique("viewalpha_toast_notice"))
            .anchor(Align2::CENTER_TOP, egui::vec2(0.0, 16.0))
            .order(Order::Foreground)
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(Color32::from_black_alpha(195))
                    .stroke(Stroke::new(1.0, Color32::from_white_alpha(50)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.label(RichText::new(text).color(Color32::WHITE).size(13.0));
                    });
            });
    }

    fn draw_overlay(&mut self, ctx: &egui::Context) {
        if !self.show_overlay {
            return;
        }

        let mut open = self.show_overlay;
        let mut sort_changed = false;
        let mut include_videos_changed = false;
        let mut settings_changed = false;
        let mut selected_projection: Option<ProjectionMode> = None;
        let mut updated_dual_params: Option<(PathBuf, DualFisheyeParams)> = None;
        let mut want_launch_video = false;

        let active_snapshot = self.active_media.as_ref().map(|a| {
            let eff = self.effective_projection_for(a);
            let dual = self.state.dual_fisheye_for(&a.path);
            let dims = a
                .media
                .content
                .first_frame()
                .map(|img| img.size)
                .or_else(|| a.texture.as_ref().map(|t| t.size()));
            (
                a.path.clone(),
                a.media.format_label.clone(),
                a.media.is_video,
                a.media.content.frame_count(),
                a.applied_rotation,
                a.texture.is_some(),
                dims,
                eff,
                dual,
            )
        });

        egui::Window::new("ViewAlpha Settings & Info")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::RIGHT_TOP, egui::vec2(-16.0, 16.0))
            .order(Order::Foreground)
            .show(ctx, |ui| {
                ui.set_min_width(325.0);

                if let Some((
                    path,
                    format_label,
                    is_video,
                    frames,
                    applied_rot,
                    has_texture,
                    dims,
                    eff_proj,
                    mut dual_params,
                )) = active_snapshot
                {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string());
                    ui.label(RichText::new(name).strong());
                    ui.label(
                        RichText::new(path.display().to_string())
                            .small()
                            .color(Color32::GRAY),
                    );

                    let rot_deg = (applied_rot as u16) * 90;
                    if let Some([w, h]) = dims {
                        if frames > 1 {
                            ui.label(format!(
                                "{w} × {h} px  ·  {format_label} ({frames} frames)  ·  Rotated {rot_deg}°"
                            ));
                        } else {
                            ui.label(format!(
                                "{w} × {h} px  ·  {format_label}  ·  Rotated {rot_deg}°"
                            ));
                        }
                    } else {
                        ui.label(format_label);
                    }

                    let folder_pos = self
                        .folder
                        .index_of(&path)
                        .map(|i| format!("{}/{}", i + 1, self.folder.entries.len()))
                        .unwrap_or_else(|| "—".to_owned());
                    let (hist_idx, hist_len) = self.history.position();
                    ui.label(format!(
                        "Folder: {folder_pos}  ·  History: {hist_idx}/{hist_len}"
                    ));

                    ui.separator();

                    ui.horizontal(|ui| {
                        if ui.button("Open File… (O)").clicked() {
                            self.pick_file_dialog();
                        }
                        if ui.button("Open Folder…").clicked() {
                            self.pick_folder_dialog();
                        }
                        if is_video && ui.button("Launch Video (V)").clicked() {
                            want_launch_video = true;
                        }
                    });

                    if has_texture {
                        ui.horizontal(|ui| {
                            if ui.button("Rotate -90° (Shift+R)").clicked() {
                                self.rotate_active(-1);
                            }
                            if ui.button("Rotate +90° (R)").clicked() {
                                self.rotate_active(1);
                            }
                            if !eff_proj.is_360()
                                && self.zoom > 1.0
                                && ui.button("Reset Zoom (0)").clicked()
                            {
                                self.zoom = 1.0;
                                self.pan = Vec2::ZERO;
                            }
                            if eff_proj.is_360() && ui.button("Reset 360° (0)").clicked() {
                                self.pano_camera.reset();
                            }
                        });

                        let mut chosen = eff_proj;
                        egui::ComboBox::from_label("Projection (3 / Shift+3)")
                            .selected_text(chosen.label())
                            .show_ui(ui, |ui| {
                                for mode in ProjectionMode::ALL {
                                    if ui
                                        .selectable_value(&mut chosen, mode, mode.label())
                                        .changed()
                                    {
                                        selected_projection = Some(chosen);
                                    }
                                }
                            });

                        if eff_proj == ProjectionMode::DualFisheye {
                            let before = dual_params;
                            ui.add(
                                egui::Slider::new(&mut dual_params.fov_deg, 150..=230)
                                    .text("Lens FOV (°)"),
                            );
                            ui.add(
                                egui::Slider::new(&mut dual_params.blend_deg, 0..=30)
                                    .text("Seam Blend (°)"),
                            );
                            ui.add(
                                egui::Slider::new(&mut dual_params.yaw_offset_deg, -180..=180)
                                    .text("Yaw Offset (°)"),
                            );
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut dual_params.swap_lenses, "Swap Left/Right Lenses");
                                if ui.button("Reset Lens").clicked() {
                                    dual_params = DualFisheyeParams::default();
                                }
                            });
                            if dual_params != before {
                                updated_dual_params = Some((path, dual_params));
                            }
                        }
                    }
                } else {
                    #[cfg(feature = "video")]
                    let active_video_info = self.active_video.as_ref().map(|v| {
                        (v.path.clone(), v.snapshot.clone())
                    });
                    #[cfg(not(feature = "video"))]
                    let active_video_info: Option<(PathBuf, ())> = None;

                    if let Some((path, snap)) = active_video_info {
                        #[cfg(feature = "video")]
                        {
                            let name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| path.display().to_string());
                            ui.label(RichText::new(name).strong());
                            ui.label(
                                RichText::new(path.display().to_string())
                                    .small()
                                    .color(Color32::GRAY),
                            );
                            ui.label(format!(
                                "{} × {} px  ·  {} / {}  ·  {:.2}x",
                                snap.width,
                                snap.height,
                                format_timestamp(snap.position),
                                format_timestamp(snap.duration),
                                snap.speed
                            ));
                            let folder_pos = self
                                .folder
                                .index_of(&path)
                                .map(|i| format!("{}/{}", i + 1, self.folder.entries.len()))
                                .unwrap_or_else(|| "—".to_owned());
                            let (hist_idx, hist_len) = self.history.position();
                            ui.label(format!(
                                "Folder: {folder_pos}  ·  History: {hist_idx}/{hist_len}"
                            ));
                            ui.separator();
                            ui.horizontal(|ui| {
                                if ui.button("Open File… (O)").clicked() {
                                    self.pick_file_dialog();
                                }
                                if ui.button("Open Folder…").clicked() {
                                    self.pick_folder_dialog();
                                }
                                if ui.button("External Player (V)").clicked() {
                                    want_launch_video = true;
                                }
                            });
                        }
                        #[cfg(not(feature = "video"))]
                        {
                            let _ = (path, snap);
                        }
                    } else {
                        ui.label("No media loaded");
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("Open File… (O)").clicked() {
                                self.pick_file_dialog();
                            }
                            if ui.button("Open Folder…").clicked() {
                                self.pick_folder_dialog();
                            }
                        });
                    }
                }

                ui.separator();
                ui.label(RichText::new("Preferences").strong());

                egui::ComboBox::from_label("Folder Sort")
                    .selected_text(self.state.settings.sort_order.label())
                    .show_ui(ui, |ui| {
                        for order in SortOrder::ALL {
                            if ui
                                .selectable_value(
                                    &mut self.state.settings.sort_order,
                                    order,
                                    order.label(),
                                )
                                .changed()
                            {
                                sort_changed = true;
                                settings_changed = true;
                            }
                        }
                    });

                let mut wrap_enabled =
                    self.state.settings.wrap_behavior == WrapBehavior::WrapAround;
                if ui
                    .checkbox(&mut wrap_enabled, WrapBehavior::WrapAround.label())
                    .changed()
                {
                    self.state.settings.wrap_behavior = if wrap_enabled {
                        WrapBehavior::WrapAround
                    } else {
                        WrapBehavior::StopAtEnds
                    };
                    settings_changed = true;
                }

                egui::ComboBox::from_label("Startup Window")
                    .selected_text(self.state.settings.startup_window_mode.label())
                    .show_ui(ui, |ui| {
                        for mode in StartupWindowMode::ALL {
                            if ui
                                .selectable_value(
                                    &mut self.state.settings.startup_window_mode,
                                    mode,
                                    mode.label(),
                                )
                                .changed()
                            {
                                settings_changed = true;
                            }
                        }
                    });

                if ui
                    .checkbox(
                        &mut self.state.settings.auto_enter_360,
                        "Auto-open 360° stills when flipping",
                    )
                    .changed()
                {
                    settings_changed = true;
                }

                if ui
                    .checkbox(
                        &mut self.state.settings.include_videos_in_folder,
                        if self.enable_builtin_video {
                            "Include videos when flipping"
                        } else {
                            "Include videos when flipping (10s preview)"
                        },
                    )
                    .changed()
                {
                    include_videos_changed = true;
                    settings_changed = true;
                }

                #[cfg(feature = "video")]
                if self.enable_builtin_video
                    && ui
                        .checkbox(
                            &mut self.state.settings.video_loop_at_end,
                            "Loop videos at end",
                        )
                        .changed()
                {
                    if let Some(backend) = self.video_backend.as_mut() {
                        backend.set_loop_at_end(self.state.settings.video_loop_at_end);
                    }
                    settings_changed = true;
                }

                ui.horizontal(|ui| {
                    ui.label("Video Player:");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.state.settings.external_video_player)
                            .desired_width(140.0)
                            .hint_text("vlc"),
                    );
                    if resp.changed() {
                        settings_changed = true;
                    }
                });

                egui::ComboBox::from_label("Background Bars")
                    .selected_text(self.state.settings.grey_shade.label())
                    .show_ui(ui, |ui| {
                        for preset in [GreyShade::DarkGrey, GreyShade::MidGrey, GreyShade::Charcoal]
                        {
                            if ui
                                .selectable_value(
                                    &mut self.state.settings.grey_shade,
                                    preset,
                                    preset.label(),
                                )
                                .changed()
                            {
                                settings_changed = true;
                            }
                        }
                        let is_custom =
                            matches!(self.state.settings.grey_shade, GreyShade::Custom(_));
                        if ui.selectable_label(is_custom, "Custom Grey").clicked() && !is_custom {
                            let rgb = self.state.settings.grey_shade.rgb();
                            self.state.settings.grey_shade = GreyShade::Custom(rgb);
                            settings_changed = true;
                        }
                    });

                if let GreyShade::Custom(ref mut rgb) = self.state.settings.grey_shade {
                    ui.horizontal(|ui| {
                        ui.label("Custom bar color:");
                        if ui.color_edit_button_srgb(rgb).changed() {
                            settings_changed = true;
                        }
                    });
                }

                egui::ComboBox::from_label("Scaling Filter")
                    .selected_text(self.state.settings.scale_filter.label())
                    .show_ui(ui, |ui| {
                        for filter in [ScaleFilter::Smooth, ScaleFilter::CrispPixels] {
                            if ui
                                .selectable_value(
                                    &mut self.state.settings.scale_filter,
                                    filter,
                                    filter.label(),
                                )
                                .changed()
                            {
                                settings_changed = true;
                            }
                        }
                    });

                ui.separator();
                let shortcut_hint = if self.enable_builtin_video {
                    "Left/Right Folder  ·  Up/Down History  ·  Space/Click Play/Pause  ·  / Settings\n\
                     M Mute  ·  L Clear A–B  ·  Hold A→B Loop / Mute / 1.0x  ·  V External Player\n\
                     R Rotate  ·  3 360°  ·  0 Reset  ·  Dbl-Click/Backspace Close  ·  Enter/Esc Fullscreen"
                } else {
                    "Left/Right Folder  ·  Up/Down History  ·  R/Shift+R Rotate  ·  / Settings\n\
                     3 Toggle 360°  ·  V Launch Video  ·  Wheel Zoom/FOV  ·  Drag Pan/Look\n\
                     0 Reset  ·  Dbl-Click Reset/Close  ·  Backspace Close  ·  Enter/Esc Fullscreen"
                };
                ui.label(
                    RichText::new(shortcut_hint)
                        .small()
                        .color(Color32::LIGHT_GRAY),
                );
            });

        self.show_overlay = open;

        if want_launch_video {
            self.launch_active_video();
        }
        if let Some(proj) = selected_projection {
            self.set_active_projection(proj);
        }
        if let Some((path, dual)) = updated_dual_params {
            self.state.set_dual_fisheye(&path, dual);
            self.pano_last_render = None;
            let _ = self.state.save_default();
        }

        if (sort_changed || include_videos_changed) && !self.folder.dir.as_os_str().is_empty() {
            let dir = self.folder.dir.clone();
            self.rescan_folder(&dir);
        }

        if settings_changed {
            let _ = self.state.save_default();
            if !self.current_projection().is_360()
                && let Some(active) = self.active_media.as_mut()
                && active.filter != self.state.settings.scale_filter
            {
                let rot = active.applied_rotation;
                Self::upload_active_frame(active, ctx, rot, self.state.settings.scale_filter);
            }
        }
    }
}

impl ActiveMedia {
    fn source_for_projection(&mut self) -> Option<&ColorImage> {
        if self.applied_rotation == 0 {
            return frame_at(&self.media.content, self.anim_frame_idx);
        }
        let need_rebuild = self
            .rotated_static_cache
            .as_ref()
            .is_none_or(|(rot, _)| *rot != self.applied_rotation);
        if need_rebuild {
            let base = frame_at(&self.media.content, self.anim_frame_idx)?;
            self.rotated_static_cache = Some((
                self.applied_rotation,
                rotate_color_image(base, self.applied_rotation),
            ));
        }
        self.rotated_static_cache.as_ref().map(|(_, img)| img)
    }
}

impl ViewAlphaApp {
    fn ensure_startup_window_mode(&mut self, ctx: &egui::Context) {
        if self.startup_window_passes_left == 0 {
            return;
        }
        self.startup_window_passes_left -= 1;

        // eframe starts the root window hidden until Frame 0 post_rendering() maps it,
        // so X11 window managers (such as KWin) can drop pre-map Maximized/Fullscreen hints.
        // Re-assert the configured startup mode once the window becomes visible.
        match self.state.settings.startup_window_mode {
            StartupWindowMode::Normal => {
                self.startup_window_passes_left = 0;
            }
            StartupWindowMode::Maximized => {
                if self.is_fullscreen || ctx.input(|i| i.viewport().maximized).unwrap_or(false) {
                    self.startup_window_passes_left = 0;
                    return;
                }
                ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
                if self.startup_window_passes_left > 0 {
                    ctx.request_repaint_after(Duration::from_millis(60));
                }
            }
            StartupWindowMode::Fullscreen => {
                if !self.is_fullscreen || ctx.input(|i| i.viewport().fullscreen).unwrap_or(false) {
                    self.startup_window_passes_left = 0;
                    return;
                }
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
                if self.startup_window_passes_left > 0 {
                    ctx.request_repaint_after(Duration::from_millis(60));
                }
            }
        }
    }
}

impl eframe::App for ViewAlphaApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.pano_interacting_this_frame = false;
        self.sync_fullscreen_state(&ctx);
        self.ensure_startup_window_mode(&ctx);
        self.handle_inputs(&ctx);
        self.poll_decoder_and_animations(&ctx);
        #[cfg(feature = "video")]
        self.poll_active_video(&ctx);

        let bg_color = self.state.settings.grey_shade.color32();
        let ppp = ctx.pixels_per_point();
        let in_360 = self.current_projection().is_360();
        let mut last_canvas = egui::Rect::NOTHING;

        egui::CentralPanel::no_frame()
            .frame(Frame::NONE.fill(bg_color))
            .show(ui, |ui| {
                let canvas = ui.available_rect_before_wrap();
                last_canvas = canvas;
                let phys_w = ((canvas.width() * ppp).round() as u32).max(128);
                let phys_h = ((canvas.height() * ppp).round() as u32).max(128);
                self.last_canvas_size_px = [phys_w, phys_h];
                self.last_canvas_max_px = phys_w.max(phys_h);

                #[allow(unused_mut)]
                let mut controls_consumed = false;
                #[cfg(feature = "video")]
                if let Some(snap) = self.active_video.as_ref().map(|v| v.snapshot.clone()) {
                    let actions = self.video_ui.handle_pointer(
                        &ctx,
                        canvas,
                        &snap,
                        self.show_overlay,
                        self.zoom > 1.001,
                    );
                    controls_consumed =
                        actions.canvas_consumed || self.video_ui.is_interacting_with_controls();
                    self.apply_video_actions(actions);
                }

                let response = ui.allocate_rect(canvas, Sense::click_and_drag());

                #[allow(unused_mut)]
                let mut has_texture = self
                    .active_media
                    .as_ref()
                    .is_some_and(|m| m.texture.is_some());
                #[cfg(feature = "video")]
                if !has_texture {
                    has_texture = self
                        .active_video
                        .as_ref()
                        .is_some_and(|v| v.texture.is_some());
                }

                if has_texture && !controls_consumed {
                    if in_360 {
                        if response.hovered() {
                            let scroll_y = ctx.input(|i| i.smooth_scroll_delta.y);
                            if scroll_y.abs() > 0.01 {
                                self.pano_camera.zoom_by_scroll(scroll_y);
                                self.pano_interacting_this_frame = true;
                            }
                        }

                        if response.dragged_by(PointerButton::Primary) {
                            let delta = response.drag_delta();
                            if delta.length_sq() > 0.0 {
                                self.pano_camera.pan_by_pixels(delta, canvas.height());
                                self.pano_interacting_this_frame = true;
                            }
                        }
                    } else {
                        if response.hovered() {
                            let scroll_y = ctx.input(|i| i.smooth_scroll_delta.y);
                            if scroll_y.abs() > 0.01 {
                                let factor = (1.0 + scroll_y * 0.0025).clamp(0.5, 2.0);
                                let cursor = ctx
                                    .input(|i| i.pointer.hover_pos())
                                    .unwrap_or_else(|| canvas.center());
                                let (next_zoom, next_pan) = viewport::zoom_around_cursor(
                                    canvas, self.zoom, self.pan, factor, cursor,
                                );
                                self.zoom = next_zoom;
                                self.pan = next_pan;
                            }
                        }

                        if response.dragged_by(PointerButton::Primary) && self.zoom > 1.0 {
                            self.pan += response.drag_delta();
                        }
                    }
                }

                if response.double_clicked() && !controls_consumed {
                    if has_texture && in_360 {
                        if self.pano_camera.fov_deg < 74.5 {
                            self.pano_camera.reset();
                        } else {
                            self.stop_active_video();
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                    } else if has_texture && self.zoom > 1.001 {
                        self.zoom = 1.0;
                        self.pan = Vec2::ZERO;
                    } else {
                        self.stop_active_video();
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                }

                response.context_menu(|ui| {
                    if ui.button("Open File… (O)").clicked() {
                        self.pick_file_dialog();
                        ui.close();
                    }
                    if ui.button("Open Folder…").clicked() {
                        self.pick_folder_dialog();
                        ui.close();
                    }
                    ui.separator();

                    #[cfg(feature = "video")]
                    if let Some(snap) = self.active_video.as_ref().map(|v| v.snapshot.clone()) {
                        let play_label = if snap.paused {
                            "Play (Space)"
                        } else {
                            "Pause (Space)"
                        };
                        if ui.button(play_label).clicked() {
                            self.toggle_video_pause();
                            ui.close();
                        }
                        let mute_label = if snap.muted {
                            "Unmute (M)"
                        } else {
                            "Mute (M)"
                        };
                        if ui.button(mute_label).clicked() {
                            self.toggle_video_mute();
                            ui.close();
                        }
                        if (snap.speed - 1.0).abs() > 0.01
                            && ui.button("Reset Speed to 1.0x").clicked()
                        {
                            if let (Some(backend), Some(session)) =
                                (self.video_backend.as_mut(), self.active_video.as_mut())
                            {
                                backend.set_speed(1.0);
                                session.snapshot.speed = 1.0;
                                self.video_ui.show_brief_readout("Speed 1.00x");
                            }
                            ui.close();
                        }
                        if !matches!(snap.ab_loop, crate::video::AbLoopState::None)
                            && ui.button("Clear A–B Loop (L)").clicked()
                        {
                            self.clear_video_ab_loop();
                            ui.close();
                        }
                        if ui.button("Launch Video in External Player (V)").clicked() {
                            self.launch_active_video();
                            ui.close();
                        }
                        if self.zoom > 1.0 && ui.button("Reset Zoom (0)").clicked() {
                            self.zoom = 1.0;
                            self.pan = Vec2::ZERO;
                            ui.close();
                        }
                        ui.separator();
                    }

                    let menu_info = self
                        .active_media
                        .as_ref()
                        .map(|a| (a.media.is_video, a.texture.is_some()));
                    if let Some((is_video, menu_has_texture)) = menu_info {
                        if is_video
                            && ui.button("Launch Video in External Player (V)").clicked()
                        {
                            self.launch_active_video();
                            ui.close();
                        }
                        if menu_has_texture {
                            let label_360 = if in_360 {
                                "Switch to 2D View (3)"
                            } else {
                                "View in 360° (3)"
                            };
                            if ui.button(label_360).clicked() {
                                self.toggle_360_view();
                                ui.close();
                            }
                            if ui.button("Rotate 90° CW (R)").clicked() {
                                self.rotate_active(1);
                                ui.close();
                            }
                            if ui.button("Rotate 90° CCW (Shift+R)").clicked() {
                                self.rotate_active(-1);
                                ui.close();
                            }
                            if !in_360 && self.zoom > 1.0 && ui.button("Reset Zoom (0)").clicked() {
                                self.zoom = 1.0;
                                self.pan = Vec2::ZERO;
                                ui.close();
                            }
                            if in_360 && ui.button("Reset 360° View (0)").clicked() {
                                self.pano_camera.reset();
                                ui.close();
                            }
                        }
                        ui.separator();
                    }
                    let fs_label = if self.is_fullscreen {
                        "Exit Fullscreen (Esc / Enter)"
                    } else {
                        "Fullscreen (Enter / F)"
                    };
                    if ui.button(fs_label).clicked() {
                        self.toggle_fullscreen(&ctx);
                        ui.close();
                    }
                    if ui.button("Settings & Info (/)").clicked() {
                        self.show_overlay = !self.show_overlay;
                        ui.close();
                    }
                });

                self.sync_pano_texture(&ctx);
                self.sync_window_title(&ctx);

                #[allow(unused_mut)]
                let mut rendered_builtin_video = false;
                #[cfg(feature = "video")]
                if let Some(video) = &self.active_video {
                    rendered_builtin_video = true;
                    if let Some(tex) = &video.texture {
                        let [tex_w, tex_h] = tex.size();
                        let img_size = [tex_w as u32, tex_h as u32];
                        self.pan = viewport::clamp_pan(canvas, img_size, self.zoom, self.pan);
                        let dest = viewport::display_rect(canvas, img_size, self.zoom, self.pan);
                        let painter = ui.painter().with_clip_rect(canvas);
                        painter.image(
                            tex.id(),
                            dest,
                            egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else if let Some(since) = self.loading_since {
                        if since.elapsed() > Duration::from_millis(150) {
                            ui.painter().text(
                                canvas.center(),
                                Align2::CENTER_CENTER,
                                "Loading video…",
                                egui::FontId::proportional(15.0),
                                contrasting_text_color(bg_color),
                            );
                        } else {
                            ctx.request_repaint_after(Duration::from_millis(160));
                        }
                    }
                }

                if rendered_builtin_video {
                    // Rendered above
                } else if let Some(active) = &self.active_media {
                    if let Some(tex) = &active.texture {
                        let [tex_w, tex_h] = tex.size();
                        let img_size = [tex_w as u32, tex_h as u32];
                        let dest = if self.current_projection().is_360() {
                            viewport::fit_rect(canvas, img_size)
                        } else {
                            self.pan = viewport::clamp_pan(canvas, img_size, self.zoom, self.pan);
                            viewport::display_rect(canvas, img_size, self.zoom, self.pan)
                        };

                        let painter = ui.painter().with_clip_rect(canvas);
                        painter.image(
                            tex.id(),
                            dest,
                            egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else if let MediaContent::VideoPreview { note, .. } = &*active.media.content {
                        let title = active
                            .path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| active.path.display().to_string());
                        let subtitle = note
                            .as_deref()
                            .unwrap_or("Press V to launch video in external player");
                        draw_centered_card(
                            ui,
                            canvas,
                            bg_color,
                            &format!("{title}\n{}\n\n{subtitle}", active.media.format_label),
                        );
                    }
                } else if let Some(err) = &self.error_message {
                    draw_centered_card(ui, canvas, bg_color, err);
                } else if let Some(since) = self.loading_since {
                    if since.elapsed() > Duration::from_millis(150) {
                        ui.painter().text(
                            canvas.center(),
                            Align2::CENTER_CENTER,
                            "Loading…",
                            egui::FontId::proportional(15.0),
                            contrasting_text_color(bg_color),
                        );
                    } else {
                        ctx.request_repaint_after(Duration::from_millis(160));
                    }
                } else {
                    let text_color = contrasting_text_color(bg_color);
                    ui.painter().text(
                        canvas.center(),
                        Align2::CENTER_CENTER,
                        "Drop media or folder here, or press O to open\n\nLeft/Right Folder  ·  Up/Down History  ·  R Rotate  ·  3 360°  ·  V Video  ·  / Settings  ·  Esc/Enter Fullscreen",
                        egui::FontId::proportional(15.0),
                        text_color,
                    );
                }
            });

        #[cfg(feature = "video")]
        if let Some(snap) = self.active_video.as_ref().map(|v| v.snapshot.clone())
            && last_canvas.is_positive()
        {
            self.video_ui.paint(&ctx, last_canvas, &snap);
        }
        #[cfg(not(feature = "video"))]
        let _ = last_canvas;

        self.draw_canvas_pills(&ctx);
        self.draw_toast_notice(&ctx);
        self.draw_overlay(&ctx);
    }
}

fn is_bound_plain_key(key: Key, shift: bool, esc_active: bool, video_active: bool) -> bool {
    match key {
        Key::ArrowLeft
        | Key::ArrowRight
        | Key::ArrowUp
        | Key::ArrowDown
        | Key::R
        | Key::F11
        | Key::F
        | Key::Enter
        | Key::Backspace
        | Key::O
        | Key::I
        | Key::Comma
        | Key::S
        | Key::Slash
        | Key::Questionmark
        | Key::Num0
        | Key::Num3 => true,
        Key::V => !shift,
        Key::Escape => esc_active,
        Key::Space => video_active,
        Key::M | Key::L => video_active && !shift,
        _ => false,
    }
}

fn frame_at(content: &MediaContent, idx: usize) -> Option<&ColorImage> {
    match content {
        MediaContent::Static(img) => Some(img),
        MediaContent::Animated { frames } => frames
            .get(idx.min(frames.len().saturating_sub(1)))
            .map(|f| &f.image),
        MediaContent::VideoPreview { thumbnail, .. } => thumbnail.as_ref(),
    }
}

fn parent_dir_for_target(target: &Path) -> Option<&Path> {
    match target.parent() {
        Some(p) if p.as_os_str().is_empty() => Some(Path::new(".")),
        other => other,
    }
}

fn pano_target_size(canvas_px: [u32; 2], half_res: bool) -> [usize; 2] {
    let w = canvas_px[0].max(1) as f32;
    let h = canvas_px[1].max(1) as f32;
    let (max_w, max_h) = if half_res {
        (1280.0_f32, 720.0_f32)
    } else {
        (2560.0_f32, 1440.0_f32)
    };
    let scale = if half_res {
        0.5_f32.min(max_w / w).min(max_h / h)
    } else {
        1.0_f32.min(max_w / w).min(max_h / h)
    };
    let out_w = ((w * scale).round() as usize).max(240);
    let out_h = ((h * scale).round() as usize).max(135);
    [out_w, out_h]
}

fn spawn_detached(program: &str, args: &[&str], target: &Path) -> io::Result<()> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = cmd.spawn()?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn draw_centered_card(ui: &mut egui::Ui, canvas: egui::Rect, bg_color: Color32, text: &str) {
    let text_color = contrasting_text_color(bg_color);
    let card_w = (canvas.width() * 0.72).clamp(240.0, 560.0);
    let card_rect = egui::Rect::from_center_size(canvas.center(), egui::vec2(card_w, 128.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(card_rect), |ui| {
        ui.centered_and_justified(|ui| {
            Frame::NONE
                .fill(Color32::from_black_alpha(150))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(18, 14))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(text).color(text_color).size(15.0)).wrap(),
                    );
                });
        });
    });
}

fn contrasting_text_color(bg: Color32) -> Color32 {
    let lum = 0.2126 * (bg.r() as f32) + 0.7152 * (bg.g() as f32) + 0.0722 * (bg.b() as f32);
    if lum > 135.0 {
        Color32::from_rgb(35, 35, 35)
    } else {
        Color32::from_rgb(205, 205, 205)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bound_plain_key_classifies_shortcuts_and_unused_keys() {
        assert!(is_bound_plain_key(Key::Slash, false, false, false));
        assert!(is_bound_plain_key(Key::Questionmark, true, false, false));
        assert!(is_bound_plain_key(Key::Enter, false, false, false));
        assert!(is_bound_plain_key(Key::Backspace, false, false, false));
        assert!(is_bound_plain_key(Key::ArrowLeft, false, false, false));
        assert!(is_bound_plain_key(Key::ArrowRight, false, false, false));
        assert!(is_bound_plain_key(Key::Escape, false, true, false));
        assert!(!is_bound_plain_key(Key::Escape, false, false, false));
        assert!(!is_bound_plain_key(Key::Space, false, true, false));
        assert!(is_bound_plain_key(Key::Space, false, true, true));
        assert!(is_bound_plain_key(Key::M, false, false, true));
        assert!(is_bound_plain_key(Key::L, false, false, true));
        assert!(!is_bound_plain_key(Key::M, false, false, false));
        assert!(!is_bound_plain_key(Key::Q, false, true, true));
        assert!(!is_bound_plain_key(Key::H, false, false, false));
        assert!(is_bound_plain_key(Key::V, false, false, false));
        assert!(!is_bound_plain_key(Key::V, true, false, false));
    }
}
