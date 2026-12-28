//! What the viewer is showing and what can be done to it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cosmic_config::{ConfigSet, CosmicConfigEntry};
use cosmic_gpui::{Hsv, MenuState, TextInput, TextInputEvent};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    AppContext, ClipboardItem, ClipboardKind, Context, Entity, FocusHandle, Image, ImageFormat,
    PathPromptOptions, RenderImage, Task, Window,
};
use image::{DynamicImage, RgbaImage, imageops};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use viewer_config::{AppTheme, ViewerConfig, WallpaperBehavior};
use viewer_core::{
    NavState, get_image_dir, image_mime_type, load_image, load_thumbnail, read_dpi, scan_dir,
};

use crate::edit::{
    self, Align, Bounds, Brush, History, Lettering, Op, Point, Shape, TextStyle, apply, point,
};
use crate::viewport::{self, Area, Grip, Ratio, View, Zoom};
use crate::{fl, system};

/// Larger pictures are scaled down for the screen, not for saving.
const MAX_TEXTURE: u32 = 8192;
pub const THUMBNAIL: u32 = 128;

pub const COLORS: [[u8; 4]; 6] = [
    [255, 255, 255, 255],
    [255, 0, 0, 255],
    [255, 166, 0, 255],
    [0, 255, 0, 255],
    [0, 0, 255, 255],
    [0, 0, 0, 255],
];
fn hsv_of(color: [u8; 4]) -> Hsv {
    let [r, g, b, _] = color.map(|c| f32::from(c) / 255.0);
    Hsv::from_rgb(r, g, b)
}

pub const WIDTHS: [f32; 5] = [2.0, 4.0, 8.0, 16.0, 32.0];
pub const TEXT_SIZES: [f32; 5] = [16.0, 24.0, 32.0, 48.0, 72.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Pen,
    Highlighter,
    Text,
    Shape(Shape),
    /// Drags shapes and text already drawn.
    Move,
}

/// Something being dragged out with the pointer.
pub enum Drag {
    Pan {
        from: (f32, f32),
        pan: (f32, f32),
    },
    Crop {
        grip: Grip,
        from: Point,
        area: Area,
    },
    Stroke(Vec<Point>),
    Shape {
        start: Point,
        end: Point,
    },
    Move {
        index: usize,
        bounds: Bounds,
        from: Point,
        to: Point,
    },
}

pub enum Mode {
    Browse,
    Crop { area: Area, ratio: Ratio },
    Markup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Details,
    Settings,
    About,
}

/// What was asked for while there were unsaved edits.
#[derive(Clone)]
pub enum Leave {
    Show(usize),
    OpenDialog { folders: bool },
    Close,
}

pub enum Dialog {
    Unsaved(Leave),
    Wallpaper(Vec<String>),
}

pub struct Toast {
    pub message: String,
    /// Files a press of Undo brings back from the trash.
    pub trashed: Vec<PathBuf>,
}

/// The picture on show, with the edits made to it.
pub struct Picture {
    pub path: PathBuf,
    original: RgbaImage,
    /// `original` with the edits applied, which is what saving writes.
    pub working: RgbaImage,
    /// One per animation frame, or one for a still picture.
    pub frames: Vec<Arc<RenderImage>>,
    delays: Vec<u32>,
    pub frame: usize,
}

impl Picture {
    pub fn size(&self) -> (f32, f32) {
        (self.working.width() as f32, self.working.height() as f32)
    }

    pub fn is_animated(&self) -> bool {
        self.delays.len() > 1
    }
}

fn texture(width: u32, height: u32, rgba: &[u8]) -> Option<Arc<RenderImage>> {
    cosmic_gpui::rgba_image(width, height, rgba)
}

fn screen_texture(image: &RgbaImage) -> Option<Arc<RenderImage>> {
    let (width, height) = image.dimensions();
    if width.max(height) <= MAX_TEXTURE {
        return texture(width, height, image.as_raw());
    }
    let scale = MAX_TEXTURE as f32 / width.max(height) as f32;
    let small = imageops::thumbnail(
        image,
        ((width as f32 * scale) as u32).max(1),
        ((height as f32 * scale) as u32).max(1),
    );
    texture(small.width(), small.height(), small.as_raw())
}

/// Whether the edited picture can be written back over `path`.
pub fn can_write(path: &Path) -> bool {
    image::ImageFormat::from_path(path).is_ok_and(|format| format.writing_enabled())
}

fn write_picture(picture: RgbaImage, path: &Path) -> Result<(), String> {
    let format = image::ImageFormat::from_path(path).map_err(|error| error.to_string())?;
    let picture = DynamicImage::ImageRgba8(picture);
    // JPEG has no alpha channel.
    let picture = if format == image::ImageFormat::Jpeg {
        DynamicImage::ImageRgb8(picture.to_rgb8())
    } else {
        picture
    };
    // Write beside the target first, so a failure leaves the old file alone.
    let mut partial = path.as_os_str().to_owned();
    partial.push(".part");
    let partial = PathBuf::from(partial);
    picture
        .save_with_format(&partial, format)
        .map_err(|error| error.to_string())
        .and_then(|()| std::fs::rename(&partial, path).map_err(|error| error.to_string()))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&partial);
        })
}

pub struct Viewer {
    runtime: Arc<tokio::runtime::Runtime>,
    config_handler: Option<cosmic_config::Config>,
    pub config: ViewerConfig,
    pub nav: NavState,
    pub thumbnails: HashMap<PathBuf, Arc<RenderImage>>,
    thumbnails_pending: HashSet<PathBuf>,
    pub picture: Option<Picture>,
    pub loading: Option<PathBuf>,
    pub error: Option<String>,
    pub history: History,
    lettering: Lettering,
    pub view: View,
    pub mode: Mode,
    pub drag: Option<Drag>,
    pub tool: Tool,
    pub color: [u8; 4],
    pub width: f32,
    pub text_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub align: Align,
    /// The font for text, or the default sans serif.
    pub family: Option<String>,
    pub families: Vec<String>,
    pub picking_color: bool,
    /// Held while the picker is open, so greys keep their hue.
    pub hsv: Hsv,
    pub text_input: Entity<TextInput>,
    /// Where the text being typed will go.
    pub text_at: Option<Point>,
    pub panel: Option<Panel>,
    pub dialog: Option<Dialog>,
    pub toast: Option<Toast>,
    pub show_sidebar: bool,
    pub menu: Entity<MenuState>,
    pub context: Entity<MenuState>,
    pub focus: FocusHandle,
    /// Where the picture's frame was last drawn, for zooming from the keyboard.
    pub frame: Area,
    pub scroll: gpui::UniformListScrollHandle,
    watcher: Option<(PathBuf, RecommendedWatcher, Task<()>)>,
    animation: Task<()>,
    /// Raised by each load, so a slow one cannot replace a newer one.
    generation: u64,
}

impl Viewer {
    pub fn new(
        runtime: Arc<tokio::runtime::Runtime>,
        config_handler: Option<cosmic_config::Config>,
        config: ViewerConfig,
        start: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let text_input = cx.new(|cx| TextInput::new(fl!("type-here"), cx));
        cx.subscribe(&text_input, |viewer: &mut Self, _, event, cx| {
            if matches!(event, TextInputEvent::Submitted) {
                viewer.place_text(cx);
            }
        })
        .detach();
        let menu = cx.new(|_| MenuState::default());
        let context = cx.new(|_| MenuState::default());
        cx.observe(&menu, |_, _, cx| cx.notify()).detach();
        cx.observe(&context, |_, _, cx| cx.notify()).detach();
        let color = config.last_color.map_or(COLORS[5], |color| {
            color.map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8)
        });
        let show_sidebar = config.show_navbar && start.is_dir();
        let lettering = Lettering::default();
        let families = lettering.families();
        let mut viewer = Self {
            runtime,
            config_handler,
            config,
            nav: NavState::new(),
            thumbnails: HashMap::new(),
            thumbnails_pending: HashSet::new(),
            picture: None,
            loading: None,
            error: None,
            history: History::default(),
            lettering,
            view: View::default(),
            mode: Mode::Browse,
            drag: None,
            tool: Tool::Pen,
            color,
            width: 4.0,
            text_size: 32.0,
            bold: false,
            italic: false,
            underline: false,
            align: Align::default(),
            family: None,
            families,
            picking_color: false,
            hsv: hsv_of(color),
            text_input,
            text_at: None,
            panel: None,
            dialog: None,
            toast: None,
            show_sidebar,
            menu,
            context,
            focus: cx.focus_handle(),
            frame: Area::new(0.0, 0.0, 800.0, 600.0),
            scroll: gpui::UniformListScrollHandle::new(),
            watcher: None,
            animation: Task::ready(()),
            generation: 0,
        };
        viewer.open(start, cx);
        viewer
    }

    fn save_config<T: serde::Serialize>(&self, key: &str, value: T) {
        if let Some(handler) = &self.config_handler
            && let Err(error) = handler.set(key, value)
        {
            log::warn!("failed to save setting {key}: {error}");
        }
    }

    pub fn reload_config(&mut self, cx: &mut Context<Self>) {
        let Some(handler) = &self.config_handler else {
            return;
        };
        let config = ViewerConfig::get_entry(handler).unwrap_or_else(|(_, config)| config);
        if config != self.config {
            self.config = config;
            cx.notify();
        }
    }

    pub fn set_theme(&mut self, theme: AppTheme, cx: &mut Context<Self>) {
        self.config.app_theme = theme;
        self.save_config("app_theme", theme);
        cosmic_gpui::CosmicTheme::set_mode(crate::theme_mode(theme), cx);
    }

    pub fn toggle_startup_sidebar(&mut self, cx: &mut Context<Self>) {
        self.config.show_navbar = !self.config.show_navbar;
        self.save_config("show_navbar", self.config.show_navbar);
        cx.notify();
    }

    /// Runs `future` on tokio and hands its answer to `then`.
    fn background<T: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        future: impl Future<Output = T> + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let handle = self.runtime.spawn(future);
        cx.spawn(async move |this, cx| {
            if let Ok(value) = handle.await {
                let _ = this.update(cx, |this, cx| {
                    then(this, value, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Lists the folder `path` is or is in, and shows `path` if it is a picture.
    pub fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(dir) = get_image_dir(&path) else {
            self.error = Some(path.display().to_string());
            cx.notify();
            return;
        };
        let select = path.is_file().then_some(path);
        let (hidden, mode, order) = (
            self.config.show_hidden_files,
            self.config.sort_mode,
            self.config.sort_order,
        );
        let scanned = dir.clone();
        self.clear_picture(cx);
        self.background(
            cx,
            async move { scan_dir(&scanned, hidden, mode, order).await },
            move |this, images, cx| {
                this.nav.set_images(dir.clone(), images, select.as_deref());
                for (_, old) in this.thumbnails.drain() {
                    cx.drop_image(old, None);
                }
                this.thumbnails_pending.clear();
                this.watch(dir, cx);
                if this.nav.current().is_none() && !this.nav.is_empty() && select.is_none() {
                    this.nav.select(0);
                }
                this.load_current(cx);
            },
        );
    }

    fn clear_picture(&mut self, cx: &mut Context<Self>) {
        if let Some(picture) = self.picture.take() {
            for frame in picture.frames {
                cx.drop_image(frame, None);
            }
        }
        self.history.clear();
        self.mode = Mode::Browse;
        self.drag = None;
        self.text_at = None;
        self.error = None;
        self.view.reset(Zoom::Fit);
        self.animation = Task::ready(());
        cx.notify();
    }

    pub fn load_current(&mut self, cx: &mut Context<Self>) {
        self.clear_picture(cx);
        let Some(path) = self.nav.current().cloned() else {
            self.loading = None;
            return;
        };
        if let Some(index) = self.nav.index() {
            self.scroll
                .scroll_to_item(index, gpui::ScrollStrategy::Center);
        }
        self.loading = Some(path.clone());
        self.generation += 1;
        let generation = self.generation;
        self.background(cx, load_image(path.clone()), move |this, loaded, cx| {
            if this.generation != generation {
                return;
            }
            this.loading = None;
            let loaded = match loaded {
                Ok(loaded) => loaded,
                Err(error) => {
                    this.error = Some(format!("{}: {error}", path.display()));
                    return;
                }
            };
            let original = loaded.image.into_rgba8();
            let frames: Vec<_> = if loaded.frames.len() > 1 {
                loaded
                    .frames
                    .iter()
                    .filter_map(|f| texture(f.width, f.height, &f.pixels))
                    .collect()
            } else {
                screen_texture(&original).into_iter().collect()
            };
            let delays = if frames.len() > 1 {
                loaded.frame_delays
            } else {
                Vec::new()
            };
            this.picture = Some(Picture {
                path,
                working: original.clone(),
                original,
                frames,
                delays,
                frame: 0,
            });
            this.animate(cx);
        });
    }

    fn animate(&mut self, cx: &mut Context<Self>) {
        if !self.picture.as_ref().is_some_and(Picture::is_animated) {
            return;
        }
        self.animation = cx.spawn(async move |this, cx| {
            loop {
                let Ok(Some(delay)) = this.update(cx, |this, _| {
                    let picture = this.picture.as_ref()?;
                    picture.delays.get(picture.frame).copied()
                }) else {
                    return;
                };
                cx.background_executor()
                    .timer(Duration::from_millis(u64::from(delay.max(20))))
                    .await;
                let advanced = this.update(cx, |this, cx| {
                    if let Some(picture) = &mut this.picture {
                        picture.frame = (picture.frame + 1) % picture.frames.len().max(1);
                        cx.notify();
                    }
                });
                if advanced.is_err() {
                    return;
                }
            }
        });
    }

    /// Decodes the sidebar picture for `path` if it has not been asked for yet.
    pub fn want_thumbnail(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.thumbnails.contains_key(&path) || !self.thumbnails_pending.insert(path.clone()) {
            return;
        }
        let wanted = path.clone();
        self.background(
            cx,
            load_thumbnail(wanted, THUMBNAIL * 2),
            move |this, loaded, _| {
                let frame = loaded.ok().and_then(|loaded| {
                    let frame = loaded.frames.first()?;
                    texture(frame.width, frame.height, &frame.pixels)
                });
                if let Some(frame) = frame {
                    this.thumbnails.insert(path, frame);
                }
            },
        );
    }

    /// Does `leave` now, or asks about unsaved edits first.
    pub fn leave(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.is_dirty() {
            self.dialog = Some(Dialog::Unsaved(leave));
            cx.notify();
        } else {
            self.carry_out(leave, window, cx);
        }
    }

    fn carry_out(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) {
        match leave {
            Leave::Show(index) => {
                if self.nav.select(index).is_some() {
                    self.load_current(cx);
                }
            }
            Leave::OpenDialog { folders } => self.open_dialog(folders, cx),
            Leave::Close => window.remove_window(),
        }
    }

    /// Answers the unsaved-edits question by dropping the edits.
    pub fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Dialog::Unsaved(leave)) = self.dialog.take() {
            self.history.clear();
            self.carry_out(leave, window, cx);
        }
        cx.notify();
    }

    pub fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.nav.index() else {
            return;
        };
        let last = self.nav.total().saturating_sub(1);
        let next = index.saturating_add_signed(by).min(last);
        if next != index {
            self.leave(Leave::Show(next), window, cx);
        }
    }

    pub fn open_dialog(&mut self, folders: bool, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: !folders,
            directories: folders,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Err(error)) => {
                    log::warn!("file chooser failed: {error:#}");
                    None
                }
                _ => None,
            };
            if let Some(path) = path {
                let _ = this.update(cx, |this, cx| this.open(path, cx));
            }
        })
        .detach();
    }

    // Edits.

    /// A still, loaded picture with nothing else being asked.
    pub fn can_edit(&self) -> bool {
        self.picture.as_ref().is_some_and(|p| !p.is_animated())
    }

    /// Redraws the screen picture from the working one.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(picture) = &mut self.picture
            && let Some(next) = screen_texture(&picture.working)
        {
            for old in std::mem::replace(&mut picture.frames, vec![next]) {
                cx.drop_image(old, None);
            }
        }
        cx.notify();
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let Some(picture) = &mut self.picture else {
            return;
        };
        let mut working = picture.original.clone();
        for op in &edit::resolved(self.history.ops()) {
            apply(op, &mut working, &mut self.lettering);
        }
        picture.working = working;
        self.refresh(cx);
    }

    fn commit(&mut self, op: Op, cx: &mut Context<Self>) {
        let Some(picture) = &mut self.picture else {
            return;
        };
        // A move redraws from the start; anything else draws on top.
        if matches!(op, Op::Move { .. }) {
            self.history.push(op);
            self.rebuild(cx);
            return;
        }
        apply(&op, &mut picture.working, &mut self.lettering);
        self.history.push(op);
        self.refresh(cx);
    }

    pub fn rotate(&mut self, left: bool, cx: &mut Context<Self>) {
        if self.can_edit() && matches!(self.mode, Mode::Browse) {
            let op = if left {
                Op::RotateLeft
            } else {
                Op::RotateRight
            };
            self.commit(op, cx);
            self.view.reset(Zoom::Fit);
        }
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        if self.history.undo() {
            self.rebuild(cx);
        }
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        if let Some(op) = self.history.redo()
            && let Some(picture) = &mut self.picture
        {
            if matches!(op, Op::Move { .. }) {
                self.rebuild(cx);
                return;
            }
            apply(&op, &mut picture.working, &mut self.lettering);
            self.refresh(cx);
        }
    }

    pub fn revert(&mut self, cx: &mut Context<Self>) {
        self.history.clear();
        self.rebuild(cx);
    }

    pub fn start_crop(&mut self, cx: &mut Context<Self>) {
        if !self.can_edit() {
            return;
        }
        let Some(picture) = &self.picture else {
            return;
        };
        self.mode = Mode::Crop {
            area: viewport::initial_crop(Ratio::Custom, picture.size()),
            ratio: Ratio::Custom,
        };
        self.view.reset(Zoom::Fit);
        cx.notify();
    }

    pub fn set_ratio(&mut self, ratio: Ratio, cx: &mut Context<Self>) {
        if let Some(picture) = &self.picture
            && matches!(self.mode, Mode::Crop { .. })
        {
            self.mode = Mode::Crop {
                area: viewport::initial_crop(ratio, picture.size()),
                ratio,
            };
            cx.notify();
        }
    }

    pub fn apply_crop(&mut self, cx: &mut Context<Self>) {
        let Mode::Crop { area, .. } = self.mode else {
            return;
        };
        self.mode = Mode::Browse;
        self.drag = None;
        let Some(picture) = &self.picture else {
            return;
        };
        let (width, height) = picture.working.dimensions();
        let x = (area.x.round().max(0.0) as u32).min(width.saturating_sub(1));
        let y = (area.y.round().max(0.0) as u32).min(height.saturating_sub(1));
        let crop_width = (area.width.round().max(1.0) as u32).min(width - x);
        let crop_height = (area.height.round().max(1.0) as u32).min(height - y);
        if (crop_width, crop_height) != (width, height) {
            self.commit(
                Op::Crop {
                    x,
                    y,
                    width: crop_width,
                    height: crop_height,
                },
                cx,
            );
        }
        cx.notify();
    }

    pub fn start_markup(&mut self, cx: &mut Context<Self>) {
        if self.can_edit() {
            self.mode = Mode::Markup;
            cx.notify();
        }
    }

    pub fn finish_mode(&mut self, cx: &mut Context<Self>) {
        self.place_text(cx);
        self.mode = Mode::Browse;
        self.drag = None;
        cx.notify();
    }

    pub fn set_color(&mut self, color: [u8; 4], cx: &mut Context<Self>) {
        self.hsv = hsv_of(color);
        self.color = color;
        self.config.last_color = Some(color.map(|c| f32::from(c) / 255.0));
        self.save_config("last_color", self.config.last_color);
        cx.notify();
    }

    /// Follows the colour picker; `settled` also remembers the colour.
    pub fn pick_color(&mut self, hsv: Hsv, settled: bool, cx: &mut Context<Self>) {
        let [r, g, b] = hsv.to_rgb().map(|c| (c * 255.0).round() as u8);
        if settled {
            self.set_color([r, g, b, 255], cx);
        } else {
            self.color = [r, g, b, 255];
            cx.notify();
        }
        self.hsv = hsv;
    }

    pub fn place_text(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.text_at.take() else {
            return;
        };
        let content = self.text_input.read(cx).text().to_string();
        self.text_input.update(cx, |input, cx| input.clear(cx));
        if !content.trim().is_empty() {
            self.commit(
                Op::Text {
                    at,
                    content,
                    color: self.color,
                    style: TextStyle {
                        size: self.text_size,
                        bold: self.bold,
                        italic: self.italic,
                        underline: self.underline,
                        align: self.align,
                        family: self.family.clone(),
                    },
                },
                cx,
            );
        }
        cx.notify();
    }

    /// The width of a stroke, in image pixels.
    pub fn brush_width(&self) -> f32 {
        match self.tool {
            Tool::Highlighter => self.width * 4.0,
            _ => self.width,
        }
    }

    // The pointer over the picture.

    pub fn press(&mut self, at: (f32, f32), window: &mut Window, cx: &mut Context<Self>) {
        let Some(picture) = &self.picture else {
            return;
        };
        let size = picture.size();
        let placed = self.view.place(self.frame, size);
        let image = viewport::to_image(at, placed, size);
        let inside = at.0 >= placed.x
            && at.1 >= placed.y
            && at.0 <= placed.x + placed.width
            && at.1 <= placed.y + placed.height;
        self.drag = match self.mode {
            Mode::Browse => Some(Drag::Pan {
                from: at,
                pan: self.view.pan,
            }),
            Mode::Crop { area, .. } => {
                let reach = 10.0 * size.0 / placed.width;
                viewport::grip(area, image, reach).map(|grip| Drag::Crop {
                    grip,
                    from: image,
                    area,
                })
            }
            Mode::Markup if !inside => None,
            Mode::Markup => match self.tool {
                Tool::Pen | Tool::Highlighter => Some(Drag::Stroke(vec![image])),
                Tool::Shape(_) => Some(Drag::Shape {
                    start: image,
                    end: image,
                }),
                Tool::Move => {
                    let original = picture.original.dimensions();
                    let original = (original.0 as f32, original.1 as f32);
                    edit::pick(self.history.ops(), original, image, &mut self.lettering).map(
                        |(index, bounds)| Drag::Move {
                            index,
                            bounds,
                            from: image,
                            to: image,
                        },
                    )
                }
                Tool::Text => {
                    self.place_text(cx);
                    self.text_at = Some(image);
                    let focus = gpui::Focusable::focus_handle(self.text_input.read(cx), cx);
                    window.focus(&focus, cx);
                    None
                }
            },
        };
        cx.notify();
    }

    pub fn moved(&mut self, at: (f32, f32), cx: &mut Context<Self>) {
        let Some(picture) = &self.picture else {
            return;
        };
        let size = picture.size();
        let placed = self.view.place(self.frame, size);
        let image = viewport::to_image(at, placed, size);
        match &mut self.drag {
            None => return,
            Some(Drag::Pan { from, pan }) => {
                self.view.pan = (pan.0 + at.0 - from.0, pan.1 + at.1 - from.1);
                self.view.clamp(self.frame, size);
            }
            Some(Drag::Crop { grip, from, area }) => {
                if let Mode::Crop {
                    area: current,
                    ratio,
                } = &mut self.mode
                {
                    *current =
                        viewport::drag_crop(*area, *grip, *from, image, ratio.value(size), size);
                }
            }
            Some(Drag::Stroke(points)) => {
                let last = points.last().copied().unwrap_or(point(-1.0, -1.0));
                if (last.x - image.x).hypot(last.y - image.y) >= 1.0 {
                    points.push(image);
                }
            }
            Some(Drag::Shape { end, .. }) => *end = image,
            Some(Drag::Move { to, .. }) => *to = image,
        }
        cx.notify();
    }

    pub fn release(&mut self, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Stroke(points)) if points.len() > 1 => {
                let brush = if self.tool == Tool::Highlighter {
                    Brush::Highlighter
                } else {
                    Brush::Pen
                };
                self.commit(
                    Op::Stroke {
                        brush,
                        points,
                        color: self.color,
                        width: self.brush_width(),
                    },
                    cx,
                );
            }
            Some(Drag::Shape { start, end }) if (start.x - end.x).hypot(start.y - end.y) >= 2.0 => {
                if let Tool::Shape(shape) = self.tool {
                    self.commit(
                        Op::Shape {
                            shape,
                            start,
                            end,
                            color: self.color,
                            width: self.width,
                        },
                        cx,
                    );
                }
            }
            Some(Drag::Move {
                index, from, to, ..
            }) if from != to => {
                if let Some(picture) = &self.picture {
                    let (width, height) = picture.original.dimensions();
                    let original = (width as f32, height as f32);
                    let op = edit::movement(self.history.ops(), original, index, from, to);
                    self.commit(op, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    // Zoom.

    pub fn zoom(&mut self, factor: f32, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
        let Some(picture) = &self.picture else {
            return;
        };
        let frame = self.frame;
        let at = at.unwrap_or((frame.x + frame.width / 2.0, frame.y + frame.height / 2.0));
        self.view.zoom_about(factor, at, frame, picture.size());
        cx.notify();
    }

    pub fn set_zoom(&mut self, zoom: Zoom, cx: &mut Context<Self>) {
        self.view.reset(zoom);
        cx.notify();
    }

    pub fn pan_by(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        if let Some(picture) = &self.picture {
            self.view.pan.0 += dx;
            self.view.pan.1 += dy;
            self.view.clamp(self.frame, picture.size());
            cx.notify();
        }
    }

    // Files.

    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picture) = &self.picture else {
            return;
        };
        if picture.is_animated() || !can_write(&picture.path) {
            self.save_as(window, cx);
        } else {
            self.write_to(picture.path.clone(), window, cx);
        }
    }

    pub fn save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picture) = &self.picture else {
            return;
        };
        let directory = picture
            .path
            .parent()
            .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
        let mut name = picture.path.file_stem().unwrap_or_default().to_owned();
        let extension = picture
            .path
            .extension()
            .filter(|_| can_write(&picture.path) && !picture.is_animated())
            .map_or_else(|| "png".into(), |e| e.to_string_lossy().into_owned());
        name.push(format!(".{extension}"));
        let chosen = cx.prompt_for_new_path(&directory, Some(&name.to_string_lossy()));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = chosen.await {
                let _ = this.update_in(cx, |this, window, cx| this.write_to(path, window, cx));
            }
        })
        .detach();
    }

    /// Saves the edited picture as `path`, then does what was waiting on it.
    fn write_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picture) = &self.picture else {
            return;
        };
        let pixels = picture.working.clone();
        let waiting = match self.dialog.take() {
            Some(Dialog::Unsaved(leave)) => Some(leave),
            other => {
                self.dialog = other;
                None
            }
        };
        let target = path.clone();
        let written = self
            .runtime
            .spawn_blocking(move || write_picture(pixels, &target));
        cx.spawn_in(window, async move |this, cx| {
            let result = written.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(()) => {
                        this.history.clear();
                        this.thumbnails.remove(&path);
                        this.thumbnails_pending.remove(&path);
                        if let Some(leave) = waiting {
                            this.carry_out(leave, window, cx);
                        } else {
                            this.open(path, cx);
                        }
                    }
                    Err(error) => {
                        this.toast = Some(Toast {
                            message: error,
                            trashed: Vec::new(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn copy_image(&mut self, cx: &mut Context<Self>) {
        let Some(picture) = &self.picture else {
            return;
        };
        let mut bytes = Vec::new();
        let written = DynamicImage::ImageRgba8(picture.working.clone()).write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        );
        // An untouched GIF goes as it is, so it keeps moving.
        let gif = picture.is_animated()
            && picture
                .path
                .extension()
                .and_then(|e| e.to_str())
                .and_then(image_mime_type)
                == Some("image/gif");
        let image = if gif {
            std::fs::read(&picture.path)
                .ok()
                .map(|data| Image::from_bytes(ImageFormat::GIF, data))
        } else {
            written
                .ok()
                .map(|()| Image::from_bytes(ImageFormat::PNG, bytes))
        };
        if let Some(image) = image {
            cx.write_clipboard(ClipboardKind::Standard, ClipboardItem::new_image(&image));
        }
    }

    pub fn copy_path(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.nav.current() {
            cx.write_clipboard(
                ClipboardKind::Standard,
                ClipboardItem::new_string(path.display().to_string()),
            );
        }
    }

    pub fn open_containing(&mut self, cx: &mut Context<Self>) {
        if let Some(dir) = self.nav.current().and_then(|p| p.parent()) {
            cx.open_with_system(dir);
        }
    }

    pub fn trash(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.nav.current().cloned() else {
            return;
        };
        match trash::delete(&path) {
            Ok(()) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.toast = Some(Toast {
                    message: name,
                    trashed: vec![path.clone()],
                });
                self.history.clear();
                self.removed(&path, cx);
            }
            Err(error) => {
                self.toast = Some(Toast {
                    message: error.to_string(),
                    trashed: Vec::new(),
                });
            }
        }
        cx.notify();
    }

    pub fn undo_trash(&mut self, cx: &mut Context<Self>) {
        let Some(toast) = self.toast.take() else {
            return;
        };
        let restored = trash::os_limited::list().and_then(|items| {
            // Only the newest copy of each path, or older ones would collide.
            let chosen: Vec<_> = toast
                .trashed
                .iter()
                .filter_map(|path| {
                    items
                        .iter()
                        .filter(|item| &item.original_path() == path)
                        .max_by_key(|item| item.time_deleted)
                        .cloned()
                })
                .collect();
            trash::os_limited::restore_all(chosen)
        });
        match restored {
            Ok(()) => {
                if let Some(path) = toast.trashed.into_iter().next() {
                    self.open(path, cx);
                }
            }
            Err(error) => {
                self.toast = Some(Toast {
                    message: error.to_string(),
                    trashed: Vec::new(),
                });
            }
        }
        cx.notify();
    }

    /// Takes a file that is gone out of the list, showing its neighbour.
    fn removed(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(dir) = self.nav.dir().map(Path::to_path_buf) else {
            return;
        };
        let index = self.nav.index();
        let was_current = self.nav.current().is_some_and(|c| c == path);
        let current = self.nav.current().cloned();
        let images: Vec<_> = self
            .nav
            .images()
            .iter()
            .filter(|p| *p != path)
            .cloned()
            .collect();
        let select = if was_current {
            index.and_then(|i| images.get(i.min(images.len().saturating_sub(1))).cloned())
        } else {
            current
        };
        self.nav.set_images(dir, images, select.as_deref());
        if was_current {
            self.load_current(cx);
        }
    }

    /// Follows files appearing and disappearing in the folder on show.
    fn watch(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if self.watcher.as_ref().is_some_and(|(d, ..)| *d == dir) {
            return;
        }
        let (mut changed, mut changes) = mpsc::channel(1);
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if event.is_ok_and(|e| !e.kind.is_access()) {
                // One waiting signal is enough to rescan.
                let _ = changed.try_send(());
            }
        })
        .and_then(|mut watcher| {
            watcher.watch(&dir, RecursiveMode::NonRecursive)?;
            Ok(watcher)
        });
        let Ok(watcher) = watcher else {
            self.watcher = None;
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            while changes.next().await.is_some() {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                while changes.try_recv().is_ok() {}
                if this.update(cx, |this, cx| this.rescan(cx)).is_err() {
                    return;
                }
            }
        });
        self.watcher = Some((dir, watcher, task));
    }

    fn rescan(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.nav.dir().map(Path::to_path_buf) else {
            return;
        };
        let (hidden, mode, order) = (
            self.config.show_hidden_files,
            self.config.sort_mode,
            self.config.sort_order,
        );
        let scanned = dir.clone();
        self.background(
            cx,
            async move { scan_dir(&scanned, hidden, mode, order).await },
            move |this, images, cx| {
                if this.nav.dir() != Some(dir.as_path()) || this.nav.images() == images {
                    return;
                }
                let index = this.nav.index();
                let current = this.nav.current().cloned();
                let gone = current.as_ref().is_some_and(|path| !path.exists());
                // A file that vanishes under unsaved edits stays on screen.
                if gone && !this.history.is_dirty() {
                    this.nav.set_images(dir, images, None);
                    if let Some(last) = this.nav.total().checked_sub(1) {
                        this.nav.select(index.unwrap_or(0).min(last));
                    }
                    this.load_current(cx);
                } else {
                    this.nav.set_images(dir, images, current.as_deref());
                    if this.picture.is_none() && this.loading.is_none() {
                        this.load_current(cx);
                    }
                }
            },
        );
    }

    // Wallpaper.

    pub fn set_wallpaper(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.nav.current().cloned() else {
            return;
        };
        if !system::is_cosmic_desktop() {
            self.toast = Some(Toast {
                message: fl!("menu-set-wallpaper"),
                trashed: Vec::new(),
            });
            log::warn!("setting the wallpaper needs the COSMIC desktop");
            cx.notify();
            return;
        }
        let outputs = system::get_cosmic_outputs();
        match self.config.wallpaper_behavior {
            WallpaperBehavior::Ask if outputs.len() > 1 => {
                self.dialog = Some(Dialog::Wallpaper(outputs));
            }
            WallpaperBehavior::CurrentDisplay => {
                self.set_wallpaper_on(&path, outputs.first().map(String::as_str), cx);
            }
            _ => self.set_wallpaper_on(&path, None, cx),
        }
        cx.notify();
    }

    pub fn set_wallpaper_on(&mut self, path: &Path, output: Option<&str>, cx: &mut Context<Self>) {
        self.dialog = None;
        if let Err(error) = system::set_wallpaper_cosmic_on(path, output) {
            self.toast = Some(Toast {
                message: error,
                trashed: Vec::new(),
            });
        }
        cx.notify();
    }

    /// The rows of the details panel.
    pub fn details(&self) -> Vec<(String, String)> {
        let Some(path) = self.nav.current() else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
            rows.push((fl!("image-type"), system::friendly_type_name(extension)));
        }
        if let Ok(meta) = std::fs::metadata(path) {
            rows.push((fl!("image-file-size"), system::format_file_size(meta.len())));
            let times = [
                (fl!("image-created"), meta.created()),
                (fl!("image-modified"), meta.modified()),
                (fl!("image-accessed"), meta.accessed()),
            ];
            for (label, time) in times {
                if let Some(time) = time.ok().and_then(system::format_system_time) {
                    rows.push((label, time));
                }
            }
        }
        if let Some(picture) = &self.picture {
            let (width, height) = picture.working.dimensions();
            rows.push((fl!("image-size"), format!("{width} x {height}")));
        }
        if let Some(dpi) = read_dpi(path) {
            rows.push((fl!("image-dpi"), format!("{dpi} pixels/inch")));
        }
        if let Some(folder) = path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
        {
            rows.push((fl!("image-folder"), folder.to_string()));
        }
        rows
    }
}
