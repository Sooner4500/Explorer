use crate::folder::{FolderIndex, SUPPORTED_IMAGE_EXTENSIONS, step_index};
use crate::history::ViewHistory;
use crate::media::{DecodeManager, DecodedMedia, MediaContent, rotate_color_image};
use crate::state::{AppState, GreyShade, ScaleFilter, SortOrder, WrapBehavior};
use crate::viewport;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Frame, Key, Order, PointerButton, Pos2, RichText, Sense,
    TextureHandle, Vec2, ViewportCommand,
};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct ActiveTexture {
    path: PathBuf,
    media: DecodedMedia,
    applied_rotation: u8,
    filter: ScaleFilter,
    texture: TextureHandle,
    anim_frame_idx: usize,
    anim_next_at: Instant,
}

pub struct ViewAlphaApp {
    egui_ctx: egui::Context,
    state: AppState,
    folder: FolderIndex,
    history: ViewHistory,
    decoder: DecodeManager,
    active_path: Option<PathBuf>,
    active_texture: Option<ActiveTexture>,
    loading_since: Option<Instant>,
    error_message: Option<String>,
    zoom: f32,
    pan: Vec2,
    is_fullscreen: bool,
    show_overlay: bool,
    last_title: String,
    last_canvas_max_px: u32,
}

impl ViewAlphaApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        initial_target: Option<PathBuf>,
        state: AppState,
    ) -> Self {
        let egui_ctx = cc.egui_ctx.clone();
        let decoder = DecodeManager::new(egui_ctx.clone());
        let mut app = Self {
            egui_ctx: egui_ctx.clone(),
            state,
            folder: FolderIndex::empty(PathBuf::new()),
            history: ViewHistory::default(),
            decoder,
            active_path: None,
            active_texture: None,
            loading_since: None,
            error_message: None,
            zoom: 1.0,
            pan: Vec2::ZERO,
            is_fullscreen: false,
            show_overlay: false,
            last_title: String::new(),
            last_canvas_max_px: 1600,
        };

        if let Some(target) = initial_target {
            app.open_target(&target, true);
        }
        app.sync_window_title(&egui_ctx);
        app
    }

    fn open_target(&mut self, target: &Path, record_history: bool) {
        if target.is_dir() {
            match FolderIndex::scan(target, self.state.settings.sort_order) {
                Ok(index) => {
                    self.folder = index;
                    if let Some(first) = self.folder.entries.first().cloned() {
                        self.open_image_with_current_folder(first, record_history);
                    } else {
                        self.active_path = None;
                        self.active_texture = None;
                        self.loading_since = None;
                        self.error_message =
                            Some(format!("No supported images found in {}", target.display()));
                    }
                }
                Err(err) => {
                    self.error_message =
                        Some(format!("Failed to read folder {}: {err}", target.display()));
                }
            }
            return;
        }

        if let Some(parent) = target.parent()
            && parent != self.folder.dir
        {
            self.rescan_folder(parent);
        }
        self.open_image_with_current_folder(target.to_path_buf(), record_history);
    }

    fn rescan_folder(&mut self, dir: &Path) {
        self.folder = FolderIndex::scan(dir, self.state.settings.sort_order)
            .unwrap_or_else(|_| FolderIndex::empty(dir.to_path_buf()));
    }

    fn open_image_with_current_folder(&mut self, path: PathBuf, record_history: bool) {
        if let Some(parent) = path.parent()
            && self.folder.dir != parent
        {
            self.rescan_folder(parent);
        }

        if record_history {
            self.history.visit(path.clone());
        }

        self.active_path = Some(path.clone());
        self.error_message = None;
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;

        let neighbors = self.neighbor_paths(&path);
        let svg_dim = self.last_canvas_max_px.max(1600);

        if let Some(cached) = self.decoder.get_cached(&path, svg_dim) {
            self.loading_since = None;
            let ctx = self.egui_ctx.clone();
            self.install_decoded_media_with_ctx(&ctx, path.clone(), cached);
            self.decoder.request(&path, &neighbors, svg_dim);
        } else {
            self.active_texture = None;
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
        if let Some(parent) = active.parent()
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

        if let Some(active) = self.active_texture.as_mut()
            && active.path == path
        {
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

    fn install_decoded_media_with_ctx(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        decoded: DecodedMedia,
    ) {
        let rot = self.state.rotation_for(&path);
        let filter = self.state.settings.scale_filter;
        let first_rotated = rotate_color_image(decoded.content.first_frame(), rot);
        let texture = ctx.load_texture(
            format!("viewalpha:{}", path.display()),
            first_rotated,
            filter.texture_options(),
        );
        let next_delay = match &*decoded.content {
            MediaContent::Animated { frames } => frames[0].delay,
            MediaContent::Static(_) => Duration::from_secs(3600),
        };
        self.active_texture = Some(ActiveTexture {
            path,
            media: decoded,
            applied_rotation: rot,
            filter,
            texture,
            anim_frame_idx: 0,
            anim_next_at: Instant::now() + next_delay,
        });
        self.loading_since = None;
        self.error_message = None;
    }

    fn upload_active_frame(
        active: &mut ActiveTexture,
        ctx: &egui::Context,
        rotation: u8,
        filter: ScaleFilter,
    ) {
        let base_frame = match &*active.media.content {
            MediaContent::Static(img) => img,
            MediaContent::Animated { frames } => {
                &frames[active.anim_frame_idx.min(frames.len() - 1)].image
            }
        };
        let rotated = rotate_color_image(base_frame, rotation);
        active.texture = ctx.load_texture(
            format!("viewalpha:{}", active.path.display()),
            rotated,
            filter.texture_options(),
        );
        active.applied_rotation = rotation;
        active.filter = filter;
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
                        self.active_texture = None;
                        self.loading_since = None;
                        self.error_message = Some(err);
                    }
                }
            }
        }

        // If active path was already cached when open_image ran before we had ctx,
        // or if an SVG needs crisper rasterization after window growth, handle it here.
        if let Some(active_path) = self.active_path.clone() {
            let needs_initial_install = self
                .active_texture
                .as_ref()
                .is_none_or(|tex| tex.path != active_path)
                && self.loading_since.is_none()
                && self.error_message.is_none();

            if needs_initial_install {
                let svg_dim = self.last_canvas_max_px.max(1600);
                if let Some(cached) = self.decoder.get_cached(&active_path, svg_dim) {
                    self.install_decoded_media_with_ctx(ctx, active_path, cached);
                }
            } else if let Some(active) = self.active_texture.as_ref()
                && let Some(rendered_dim) = active.media.svg_render_dim
            {
                let desired = self.last_canvas_max_px.clamp(1600, 4096);
                if rendered_dim + 256 < desired && rendered_dim < 4096 {
                    let neighbors = self.neighbor_paths(&active_path);
                    self.decoder.request(&active_path, &neighbors, desired);
                }
            }
        }

        // Advance animated GIF/WebP/APNG/JXL frame if due.
        if let Some(active) = self.active_texture.as_mut()
            && let MediaContent::Animated { frames } = &*active.media.content
            && frames.len() > 1
        {
            let now = Instant::now();
            if now >= active.anim_next_at {
                active.anim_frame_idx = (active.anim_frame_idx + 1) % frames.len();
                let frame = &frames[active.anim_frame_idx];
                let rotated = rotate_color_image(&frame.image, active.applied_rotation);
                active.texture.set(rotated, active.filter.texture_options());
                active.anim_next_at = now + frame.delay;
                ctx.request_repaint_after(frame.delay);
            } else {
                ctx.request_repaint_after(active.anim_next_at.saturating_duration_since(now));
            }
        }
    }

    fn pick_file_dialog(&mut self) {
        let picked = rfd::FileDialog::new()
            .add_filter("Supported Images", SUPPORTED_IMAGE_EXTENSIONS)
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

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.is_fullscreen = !self.is_fullscreen;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.is_fullscreen));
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

        let (
            left,
            right,
            up,
            down,
            rotate_cw,
            rotate_ccw,
            toggle_fs,
            esc,
            open_file,
            toggle_overlay,
            reset_zoom,
        ) = ctx.input(|i| {
            let cmd = i.modifiers.command || i.modifiers.ctrl;
            let shift = i.modifiers.shift;
            (
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::R) && !shift && !cmd,
                i.key_pressed(Key::R) && shift && !cmd,
                i.key_pressed(Key::F11) || (i.key_pressed(Key::F) && !cmd),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::O),
                i.key_pressed(Key::I) || i.key_pressed(Key::Comma) || i.key_pressed(Key::S),
                i.key_pressed(Key::Num0),
            )
        });

        if esc {
            if self.show_overlay {
                self.show_overlay = false;
            } else if self.is_fullscreen {
                self.toggle_fullscreen(ctx);
            }
        }
        if toggle_fs {
            self.toggle_fullscreen(ctx);
        }
        if toggle_overlay {
            self.show_overlay = !self.show_overlay;
        }
        if open_file {
            self.pick_file_dialog();
        }
        if left {
            self.step_folder(-1);
        } else if right {
            self.step_folder(1);
        }
        if up {
            self.step_history_back();
        } else if down {
            self.step_history_forward();
        }
        if rotate_cw {
            self.rotate_active(1);
        } else if rotate_ccw {
            self.rotate_active(-1);
        }
        if reset_zoom {
            self.zoom = 1.0;
            self.pan = Vec2::ZERO;
        }
    }

    fn draw_overlay(&mut self, ctx: &egui::Context) {
        if !self.show_overlay {
            return;
        }

        let mut open = self.show_overlay;
        let mut sort_changed = false;
        let mut settings_changed = false;

        egui::Window::new("ViewAlpha Settings & Info")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::RIGHT_TOP, egui::vec2(-16.0, 16.0))
            .order(Order::Foreground)
            .show(ctx, |ui| {
                ui.set_min_width(310.0);

                if let Some(path) = &self.active_path {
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

                    if let Some(tex) = &self.active_texture {
                        let [w, h] = tex.texture.size();
                        let rot_deg = (tex.applied_rotation as u16) * 90;
                        let frames = tex.media.content.frame_count();
                        if frames > 1 {
                            ui.label(format!(
                                "{w} × {h} px  ·  {} ({frames} frames)  ·  Rotated {rot_deg}°",
                                tex.media.format_label
                            ));
                        } else {
                            ui.label(format!(
                                "{w} × {h} px  ·  {}  ·  Rotated {rot_deg}°",
                                tex.media.format_label
                            ));
                        }
                    }

                    let folder_pos = self
                        .folder
                        .index_of(path)
                        .map(|i| format!("{}/{}", i + 1, self.folder.entries.len()))
                        .unwrap_or_else(|| "—".to_owned());
                    let (hist_idx, hist_len) = self.history.position();
                    ui.label(format!(
                        "Folder: {folder_pos}  ·  History: {hist_idx}/{hist_len}"
                    ));
                } else {
                    ui.label("No image loaded");
                }

                ui.separator();

                ui.horizontal(|ui| {
                    if ui.button("Open File… (O)").clicked() {
                        self.pick_file_dialog();
                    }
                    if ui.button("Open Folder…").clicked() {
                        self.pick_folder_dialog();
                    }
                });

                if self.active_path.is_some() {
                    ui.horizontal(|ui| {
                        if ui.button("Rotate -90° (Shift+R)").clicked() {
                            self.rotate_active(-1);
                        }
                        if ui.button("Rotate +90° (R)").clicked() {
                            self.rotate_active(1);
                        }
                        if self.zoom > 1.0 && ui.button("Reset Zoom (0)").clicked() {
                            self.zoom = 1.0;
                            self.pan = Vec2::ZERO;
                        }
                    });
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
                ui.label(
                    RichText::new(
                        "Left/Right Folder  ·  Up/Down History  ·  R/Shift+R Rotate\n\
                         Wheel Zoom  ·  Drag Pan  ·  0/Dbl-Click Reset\n\
                         F/F11 Fullscreen  ·  O Open  ·  I/,/Right-Click Overlay",
                    )
                    .small()
                    .color(Color32::LIGHT_GRAY),
                );
            });

        self.show_overlay = open;

        if sort_changed && !self.folder.dir.as_os_str().is_empty() {
            let dir = self.folder.dir.clone();
            self.rescan_folder(&dir);
        }

        if settings_changed {
            let _ = self.state.save_default();
            if let Some(active) = self.active_texture.as_mut()
                && active.filter != self.state.settings.scale_filter
            {
                let rot = active.applied_rotation;
                Self::upload_active_frame(active, ctx, rot, self.state.settings.scale_filter);
            }
        }
    }
}

impl eframe::App for ViewAlphaApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_inputs(&ctx);
        self.poll_decoder_and_animations(&ctx);
        self.sync_window_title(&ctx);

        let bg_color = self.state.settings.grey_shade.color32();
        let ppp = ctx.pixels_per_point();

        egui::CentralPanel::no_frame()
            .frame(Frame::NONE.fill(bg_color))
            .show(ui, |ui| {
                let canvas = ui.available_rect_before_wrap();
                self.last_canvas_max_px =
                    ((canvas.width().max(canvas.height()) * ppp).round() as u32).max(128);

                let response = ui.allocate_rect(canvas, Sense::click_and_drag());

                // Mouse zoom & pan interactions over the image canvas.
                if self.active_texture.is_some() {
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

                    if response.double_clicked() {
                        self.zoom = 1.0;
                        self.pan = Vec2::ZERO;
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
                    if self.active_path.is_some() {
                        if ui.button("Rotate 90° CW (R)").clicked() {
                            self.rotate_active(1);
                            ui.close();
                        }
                        if ui.button("Rotate 90° CCW (Shift+R)").clicked() {
                            self.rotate_active(-1);
                            ui.close();
                        }
                        if self.zoom > 1.0 && ui.button("Reset Zoom (0)").clicked() {
                            self.zoom = 1.0;
                            self.pan = Vec2::ZERO;
                            ui.close();
                        }
                        ui.separator();
                    }
                    let fs_label = if self.is_fullscreen {
                        "Exit Fullscreen (F)"
                    } else {
                        "Fullscreen (F)"
                    };
                    if ui.button(fs_label).clicked() {
                        self.toggle_fullscreen(&ctx);
                        ui.close();
                    }
                    if ui.button("Settings & Info (,)").clicked() {
                        self.show_overlay = !self.show_overlay;
                        ui.close();
                    }
                });

                if let Some(active) = &self.active_texture {
                    let [tex_w, tex_h] = active.texture.size();
                    let img_size = [tex_w as u32, tex_h as u32];
                    self.pan = viewport::clamp_pan(canvas, img_size, self.zoom, self.pan);
                    let dest = viewport::display_rect(canvas, img_size, self.zoom, self.pan);

                    let painter = ui.painter().with_clip_rect(canvas);
                    painter.image(
                        active.texture.id(),
                        dest,
                        egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else if let Some(err) = &self.error_message {
                    let text_color = contrasting_text_color(bg_color);
                    let card_bg = Color32::from_black_alpha(130);
                    let rect = egui::Rect::from_center_size(
                        canvas.center(),
                        egui::vec2((canvas.width() * 0.7).min(520.0), 96.0),
                    );
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(8), card_bg);
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        err,
                        egui::FontId::proportional(15.0),
                        text_color,
                    );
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
                        "Drop an image or folder here, or press O to open\n\nLeft/Right Folder  ·  Up/Down History  ·  R Rotate  ·  Right-Click / , Settings",
                        egui::FontId::proportional(15.0),
                        text_color,
                    );
                }
            });

        self.draw_overlay(&ctx);
    }
}

fn contrasting_text_color(bg: Color32) -> Color32 {
    let lum = 0.2126 * (bg.r() as f32) + 0.7152 * (bg.g() as f32) + 0.0722 * (bg.b() as f32);
    if lum > 135.0 {
        Color32::from_rgb(35, 35, 35)
    } else {
        Color32::from_rgb(205, 205, 205)
    }
}
