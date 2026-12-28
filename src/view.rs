//! The window: menus, the folder sidebar, the picture and the tools.

use std::sync::Arc;

use cosmic_gpui::{
    Button, ButtonKind, ColorPicker, CosmicTheme, Dropdown, MenuEntry, about, body, caption, card,
    context_menu, header_bar, heading, menu_bar, radius, resize_edges, rgba, spinner, switch,
    title4, window_frame,
};
use gpui::{
    AnyElement, App, Bounds, ContentMask, Context, Corners, CursorStyle, DispatchPhase, Entity,
    HitboxBehavior, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ObjectFit, PathBuilder, Pixels, Render, Rgba, ScrollDelta, ScrollEvent, Window, canvas, div,
    fill, img, point, prelude::*, px, size, uniform_list,
};

use crate::app::{COLORS, Dialog, Drag, Leave, Mode, Panel, TEXT_SIZES, Tool, Viewer, WIDTHS};
use crate::edit::{self, Align, Brush, Shape};
use crate::viewport::{self, Area, Ratio, Zoom};
use crate::{actions, fl};

const SIDEBAR: f32 = 152.0;
const CELL: f32 = 136.0;
const PANEL: f32 = 320.0;

/// A click that calls into the viewer.
fn on<E>(
    viewer: &Entity<Viewer>,
    call: impl Fn(&mut Viewer, &mut Window, &mut Context<Viewer>) + 'static,
) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    let viewer = viewer.clone();
    move |_, window, cx| viewer.update(cx, |viewer, cx| call(viewer, window, cx))
}

fn menus(viewer: &Viewer) -> Vec<(gpui::SharedString, Vec<MenuEntry>)> {
    let mut file = vec![
        MenuEntry::new(fl!("menu-open-file"), actions::OpenFile),
        MenuEntry::new(fl!("menu-open-folder"), actions::OpenFolder),
    ];
    let mut edit = Vec::new();
    let mut view = Vec::new();
    // Lines that need a picture are left out rather than shown dead.
    if viewer.picture.is_some() {
        file.extend([
            MenuEntry::new(fl!("menu-open-containing"), actions::OpenContaining),
            MenuEntry::Divider,
            MenuEntry::new(fl!("menu-save"), actions::Save),
            MenuEntry::new(fl!("menu-save-as"), actions::SaveAs),
            MenuEntry::Divider,
            MenuEntry::new(fl!("menu-set-wallpaper"), actions::SetWallpaper),
            MenuEntry::new(fl!("menu-move-to-trash"), actions::Trash),
        ]);
        edit.extend([
            MenuEntry::new(fl!("menu-undo"), actions::Undo),
            MenuEntry::new(fl!("menu-redo"), actions::Redo),
            MenuEntry::new(fl!("menu-revert-all"), actions::Revert),
            MenuEntry::Divider,
            MenuEntry::new(fl!("menu-copy-to-clipboard"), actions::CopyImage),
            MenuEntry::new(fl!("menu-copy-file-path"), actions::CopyPath),
            MenuEntry::Divider,
            MenuEntry::new(fl!("menu-rotate-left"), actions::RotateLeft),
            MenuEntry::new(fl!("menu-rotate-right"), actions::RotateRight),
        ]);
        view.extend([
            MenuEntry::new(fl!("menu-zoom-in"), actions::ZoomIn),
            MenuEntry::new(fl!("menu-zoom-out"), actions::ZoomOut),
            MenuEntry::new(fl!("menu-fit-to-view"), actions::Fit),
            MenuEntry::new(fl!("menu-actual-size"), actions::ActualSize),
            MenuEntry::Divider,
            MenuEntry::new(fl!("menu-image-details"), actions::Details),
        ]);
    }
    file.extend([
        MenuEntry::Divider,
        MenuEntry::new(fl!("menu-quit"), actions::Quit),
    ]);
    view.extend([
        MenuEntry::new(fl!("menu-fullscreen"), actions::Fullscreen),
        MenuEntry::Divider,
        MenuEntry::new(fl!("menu-settings"), actions::Settings),
        MenuEntry::new(fl!("menu-about"), actions::About),
    ]);
    let mut menus = vec![(fl!("menu-file").into(), file)];
    if !edit.is_empty() {
        menus.push((fl!("menu-edit").into(), edit));
    }
    menus.push((fl!("menu-view").into(), view));
    menus
}

fn context_entries() -> Vec<MenuEntry> {
    vec![
        MenuEntry::new(fl!("menu-copy-to-clipboard"), actions::CopyImage),
        MenuEntry::new(fl!("menu-copy-file-path"), actions::CopyPath),
        MenuEntry::new(fl!("menu-revert-all"), actions::Revert),
        MenuEntry::new(fl!("menu-image-details"), actions::Details),
        MenuEntry::new(fl!("menu-set-wallpaper"), actions::SetWallpaper),
        MenuEntry::new(fl!("menu-move-to-trash"), actions::Trash),
    ]
}

fn sidebar(viewer: &Viewer, entity: &Entity<Viewer>, cx: &App) -> impl IntoElement {
    let theme = CosmicTheme::get(cx);
    let accent = rgba(theme.accent_color());
    let hover = rgba(theme.text_button.hover);
    let corner = radius(theme.radius_s());
    let entity = entity.clone();
    let count = viewer.nav.total();
    uniform_list("folder", count, move |range, _, cx| {
        range
            .map(|index| {
                let viewer = entity.read(cx);
                let path = viewer.nav.images().get(index).cloned();
                let picture = path
                    .as_ref()
                    .and_then(|p| viewer.thumbnails.get(p))
                    .cloned();
                let selected = viewer.nav.index() == Some(index);
                if picture.is_none()
                    && let Some(path) = path
                {
                    entity.update(cx, |viewer, cx| viewer.want_thumbnail(path, cx));
                }
                div().w_full().h(px(CELL)).p(px(4.0)).child(
                    div()
                        .id(("thumbnail", index))
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(corner)
                        .border_2()
                        .border_color(if selected {
                            accent
                        } else {
                            gpui::transparent_black().into()
                        })
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .children(picture.map(|picture| {
                            img(picture).size_full().object_fit(ObjectFit::ScaleDown)
                        }))
                        .on_click(on(&entity, move |viewer, window, cx| {
                            viewer.leave(Leave::Show(index), window, cx)
                        })),
                )
            })
            .collect()
    })
    .track_scroll(&viewer.scroll)
    .flex_none()
    .h_full()
    .w(px(SIDEBAR))
}

fn screen_point(at: (f32, f32)) -> gpui::Point<Pixels> {
    point(px(at.0), px(at.1))
}

fn screen_area(area: Area) -> Bounds<Pixels> {
    Bounds::new(
        screen_point((area.x, area.y)),
        size(px(area.width), px(area.height)),
    )
}

fn color(rgba: [u8; 4]) -> Rgba {
    Rgba {
        r: f32::from(rgba[0]) / 255.0,
        g: f32::from(rgba[1]) / 255.0,
        b: f32::from(rgba[2]) / 255.0,
        a: f32::from(rgba[3]) / 255.0,
    }
}

/// Draws what is being dragged out, in screen space.
fn preview(viewer: &Viewer, placed: Area, image: (f32, f32), window: &mut Window) {
    let scale = placed.width / image.0;
    let (paths, paint, width) = match (&viewer.drag, viewer.tool) {
        (Some(Drag::Stroke(points)), tool) => {
            let brush = if tool == Tool::Highlighter {
                Brush::Highlighter
            } else {
                Brush::Pen
            };
            let path = edit::Path {
                points: points.clone(),
                closed: false,
                fill: false,
            };
            (
                vec![path],
                edit::brush_color(brush, viewer.color),
                viewer.brush_width(),
            )
        }
        (Some(Drag::Shape { start, end }), Tool::Shape(shape)) => (
            edit::outline(shape, *start, *end, viewer.width),
            viewer.color,
            viewer.width,
        ),
        // The shape or text being dragged shows as a box where it will land.
        (
            Some(Drag::Move {
                bounds, from, to, ..
            }),
            _,
        ) => {
            let shift = (to.x - from.x, to.y - from.y);
            let at = |x: f32, y: f32| edit::point(x + shift.0, y + shift.1);
            let path = edit::Path {
                points: vec![
                    at(bounds.min.x, bounds.min.y),
                    at(bounds.max.x, bounds.min.y),
                    at(bounds.max.x, bounds.max.y),
                    at(bounds.min.x, bounds.max.y),
                ],
                closed: true,
                fill: false,
            };
            (vec![path], viewer.color, 1.0 / scale)
        }
        _ => return,
    };
    for path in paths {
        let points: Vec<_> = path
            .points
            .iter()
            .map(|p| screen_point(viewport::to_screen(*p, placed, image)))
            .collect();
        let mut builder = if path.fill {
            PathBuilder::fill()
        } else {
            PathBuilder::stroke(px((width * scale).max(1.0)))
        };
        builder.add_polygon(&points, path.closed);
        if let Ok(built) = builder.build() {
            window.paint_path(built, color(paint));
        }
    }
}

/// Dims what a crop would cut off and draws the handles.
fn crop_overlay(area: Area, placed: Area, image: (f32, f32), accent: Rgba, window: &mut Window) {
    let scale = placed.width / image.0;
    let crop = Area::new(
        placed.x + area.x * scale,
        placed.y + area.y * scale,
        area.width * scale,
        area.height * scale,
    );
    let shade = Rgba {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.55,
    };
    let (right, bottom) = (crop.x + crop.width, crop.y + crop.height);
    for dim in [
        Area::new(placed.x, placed.y, placed.width, crop.y - placed.y),
        Area::new(
            placed.x,
            bottom,
            placed.width,
            placed.y + placed.height - bottom,
        ),
        Area::new(placed.x, crop.y, crop.x - placed.x, crop.height),
        Area::new(right, crop.y, placed.x + placed.width - right, crop.height),
    ] {
        window.paint_quad(fill(screen_area(dim), shade));
    }
    window.paint_quad(gpui::outline(
        screen_area(crop),
        accent,
        gpui::BorderStyle::Solid,
    ));
    for x in [crop.x, crop.x + crop.width / 2.0, right] {
        for y in [crop.y, crop.y + crop.height / 2.0, bottom] {
            if x == crop.x + crop.width / 2.0 && y == crop.y + crop.height / 2.0 {
                continue;
            }
            let handle = Area::new(x - 5.0, y - 5.0, 10.0, 10.0);
            window.paint_quad(fill(screen_area(handle), accent).corner_radii(px(5.0)));
        }
    }
}

/// The picture itself, which also takes the pointer.
fn picture_canvas(entity: &Entity<Viewer>) -> impl IntoElement {
    let prepaint = entity.clone();
    let paint = entity.clone();
    canvas(
        move |bounds, window, cx| {
            prepaint.update(cx, |viewer, _| {
                viewer.frame = Area::new(
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                    f32::from(bounds.size.width),
                    f32::from(bounds.size.height),
                );
            });
            window.insert_hitbox(bounds, HitboxBehavior::Normal)
        },
        move |bounds, hitbox, window, cx| {
            let entity = paint;
            let accent = rgba(CosmicTheme::get(cx).accent_color());
            let viewer = entity.read(cx);
            if let Some(picture) = &viewer.picture {
                let image = picture.size();
                let placed = viewer.view.place(viewer.frame, image);
                let frame = picture.frames.get(picture.frame).cloned();
                if matches!(viewer.mode, Mode::Markup) {
                    window.set_cursor_style(CursorStyle::Crosshair, &hitbox);
                }
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    if let Some(frame) = frame
                        && let Err(error) = window.paint_image(
                            bounds,
                            screen_area(placed),
                            Corners::default(),
                            Arc::clone(&frame),
                            0,
                            false,
                        )
                    {
                        log::error!("failed to draw the picture: {error:#}");
                    }
                    preview(entity.read(cx), placed, image, window);
                    if let Mode::Crop { area, .. } = entity.read(cx).mode {
                        crop_overlay(area, placed, image, accent, window);
                    }
                });
            }

            window.on_mouse_event({
                let (entity, hitbox) = (entity.clone(), hitbox.clone());
                move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                        return;
                    }
                    let at = (f32::from(event.position.x), f32::from(event.position.y));
                    entity.update(cx, |viewer, cx| match event.button {
                        MouseButton::Left if event.click_count == 2 => {
                            if matches!(viewer.mode, Mode::Browse) {
                                viewer.set_zoom(Zoom::Fit, cx);
                            }
                        }
                        MouseButton::Left => {
                            // Or the window takes the focus back from the text box.
                            window.prevent_default();
                            viewer.press(at, window, cx)
                        }
                        MouseButton::Right
                            if matches!(viewer.mode, Mode::Browse) && viewer.picture.is_some() =>
                        {
                            viewer
                                .context
                                .update(cx, |menu, cx| menu.open_at(event.position, window, cx));
                        }
                        _ => {}
                    });
                }
            });
            window.on_mouse_event({
                let entity = entity.clone();
                move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && entity.read(cx).drag.is_some() {
                        let at = (f32::from(event.position.x), f32::from(event.position.y));
                        entity.update(cx, |viewer, cx| {
                            if event.pressed_button == Some(MouseButton::Left) {
                                viewer.moved(at, cx);
                            } else {
                                // The button came up somewhere it was not seen.
                                viewer.release(cx);
                            }
                        });
                    }
                }
            });
            window.on_mouse_event({
                let entity = entity.clone();
                move |_: &MouseUpEvent, _, _, cx| {
                    if entity.read(cx).drag.is_some() {
                        entity.update(cx, |viewer, cx| viewer.release(cx));
                    }
                }
            });
            window.on_mouse_event({
                move |event: &ScrollEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                        return;
                    }
                    let at = (f32::from(event.position.x), f32::from(event.position.y));
                    // A wheel zooms; a touchpad moves the picture unless Ctrl is held.
                    entity.update(cx, |viewer, cx| match event.delta {
                        ScrollDelta::Pages(pages) => {
                            viewer.zoom(1.5_f32.powf(pages.y), Some(at), cx)
                        }
                        ScrollDelta::Lines(lines) => {
                            viewer.zoom(1.15_f32.powf(lines.y), Some(at), cx)
                        }
                        ScrollDelta::Pixels(pixels) if event.modifiers.control => {
                            viewer.zoom(1.0025_f32.powf(f32::from(pixels.y)), Some(at), cx)
                        }
                        ScrollDelta::Pixels(pixels) => {
                            viewer.pan_by(f32::from(pixels.x), f32::from(pixels.y), cx)
                        }
                    });
                }
            });
        },
    )
    .size_full()
}

/// The box for typing text, hung where the text will go.
fn text_entry(viewer: &Viewer, entity: &Entity<Viewer>, cx: &App) -> Option<AnyElement> {
    let at = viewer.text_at?;
    let picture = viewer.picture.as_ref()?;
    let placed = viewer.view.place(viewer.frame, picture.size());
    let (x, y) = viewport::to_screen(at, placed, picture.size());
    let width = 260.0;
    let left = (x - viewer.frame.x).clamp(0.0, (viewer.frame.width - width).max(0.0));
    let top = (y - viewer.frame.y).clamp(0.0, (viewer.frame.height - 80.0).max(0.0));
    Some(
        card(cx)
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .p(px(6.0))
            .gap(px(6.0))
            .occlude()
            .child(viewer.text_input.clone())
            .child(
                div().flex().justify_end().child(
                    Button::new("place-text", fl!("toolbar-apply"))
                        .kind(ButtonKind::Suggested)
                        .on_click(on(entity, |viewer, _, cx| viewer.place_text(cx))),
                ),
            )
            .into_any_element(),
    )
}

fn tool_row() -> gpui::Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .px(px(8.0))
        .py(px(6.0))
}

fn shape_label(shape: Shape) -> String {
    match shape {
        Shape::Rectangle => fl!("shapes-rectangle"),
        Shape::Block => fl!("shapes-block"),
        Shape::Ellipse => fl!("shapes-ellipse"),
        Shape::Arrow => fl!("shapes-arrow"),
        Shape::Line => fl!("shapes-line"),
        Shape::Star => fl!("shapes-star"),
        Shape::Polygon => fl!("shapes-polygon"),
    }
}

fn ratio_label(ratio: Ratio, portrait: bool) -> String {
    match ratio {
        Ratio::Custom => fl!("crop-custom"),
        Ratio::Original => fl!("crop-original"),
        Ratio::Fixed(w, h) if portrait => format!("{h}:{w}"),
        Ratio::Fixed(w, h) => format!("{w}:{h}"),
    }
}

fn toolbar(viewer: &Viewer, entity: &Entity<Viewer>, cx: &App) -> AnyElement {
    let Some(picture) = &viewer.picture else {
        return div().into_any_element();
    };
    let button =
        |id: (&'static str, usize), label: String| Button::new(id, label).kind(ButtonKind::Text);
    match viewer.mode {
        Mode::Browse => {
            let percent = viewer
                .view
                .scale((viewer.frame.width, viewer.frame.height), picture.size())
                * 100.0;
            let still = viewer.can_edit();
            tool_row()
                .child(
                    button(("rotate", 0), fl!("toolbar-rotate-left"))
                        .disabled(!still)
                        .on_click(on(entity, |v, _, cx| v.rotate(true, cx))),
                )
                .child(
                    button(("rotate", 1), fl!("toolbar-rotate-right"))
                        .disabled(!still)
                        .on_click(on(entity, |v, _, cx| v.rotate(false, cx))),
                )
                .child(
                    button(("crop", 0), fl!("toolbar-crop"))
                        .disabled(!still)
                        .on_click(on(entity, |v, _, cx| v.start_crop(cx))),
                )
                .child(
                    button(("markup", 0), fl!("toolbar-annotate"))
                        .disabled(!still)
                        .on_click(on(entity, |v, _, cx| v.start_markup(cx))),
                )
                .child(div().w(px(16.0)))
                .child(
                    button(("zoom", 0), "−".into())
                        .on_click(on(entity, |v, _, cx| v.zoom(1.0 / 1.25, None, cx))),
                )
                .child(body(format!("{percent:.0}%")).w(px(48.0)).text_center())
                .child(
                    button(("zoom", 1), "+".into())
                        .on_click(on(entity, |v, _, cx| v.zoom(1.25, None, cx))),
                )
                .child(
                    button(("fit", 0), fl!("menu-fit-to-view"))
                        .on_click(on(entity, |v, _, cx| v.set_zoom(Zoom::Fit, cx))),
                )
                .when(viewer.history.is_dirty(), |row| {
                    row.child(div().w(px(16.0)))
                        .child(
                            Button::new("save", fl!("toolbar-save"))
                                .kind(ButtonKind::Suggested)
                                .on_click(on(entity, |v, window, cx| v.save(window, cx))),
                        )
                        .child(
                            button(("save-as", 0), fl!("toolbar-save-as"))
                                .on_click(on(entity, |v, window, cx| v.save_as(window, cx))),
                        )
                })
                .into_any_element()
        }
        Mode::Crop { ratio, .. } => {
            let (width, height) = picture.size();
            let portrait = height > width;
            tool_row()
                .children(Ratio::ALL.into_iter().enumerate().map(|(index, choice)| {
                    button(("ratio", index), ratio_label(choice, portrait))
                        .selected(choice == ratio)
                        .on_click(on(entity, move |v, _, cx| v.set_ratio(choice, cx)))
                }))
                .child(div().w(px(16.0)))
                .child(
                    button(("crop-cancel", 0), fl!("toolbar-cancel"))
                        .on_click(on(entity, |v, _, cx| v.finish_mode(cx))),
                )
                .child(
                    Button::new("crop-apply", fl!("toolbar-apply"))
                        .kind(ButtonKind::Suggested)
                        .on_click(on(entity, |v, _, cx| v.apply_crop(cx))),
                )
                .into_any_element()
        }
        Mode::Markup => {
            let choose = |id: (&'static str, usize), label: String, tool: Tool| {
                button(id, label).selected(viewer.tool == tool).on_click(on(
                    entity,
                    move |v, _, cx| {
                        v.place_text(cx);
                        v.tool = tool;
                        cx.notify();
                    },
                ))
            };
            let tools = tool_row()
                .child(choose(("tool", 0), fl!("drawing-pen"), Tool::Pen))
                .child(choose(
                    ("tool", 1),
                    fl!("drawing-highlighter"),
                    Tool::Highlighter,
                ))
                .child(choose(("tool", 2), fl!("text-tool"), Tool::Text))
                .child(choose(("tool", 3), fl!("toolbar-select"), Tool::Move))
                .children(Shape::ALL.into_iter().enumerate().map(|(index, shape)| {
                    choose(("shape", index), shape_label(shape), Tool::Shape(shape))
                }));
            let accent = rgba(CosmicTheme::get(cx).accent_color());
            let swatches = COLORS.into_iter().enumerate().map(|(index, choice)| {
                div()
                    .id(("color", index))
                    .tab_index(0)
                    .size(px(24.0))
                    .rounded_full()
                    .border_2()
                    .border_color(if viewer.color == choice {
                        accent
                    } else {
                        Rgba {
                            r: 0.5,
                            g: 0.5,
                            b: 0.5,
                            a: 0.6,
                        }
                    })
                    .bg(color(choice))
                    .cursor_pointer()
                    .on_click(on(entity, move |v, _, cx| v.set_color(choice, cx)))
            });
            let mut options = tool_row()
                .children(swatches)
                .child(
                    button(("custom-color", 0), fl!("color-custom"))
                        .selected(viewer.picking_color)
                        .on_click(on(entity, |v, _, cx| {
                            v.picking_color = !v.picking_color;
                            cx.notify();
                        })),
                )
                .child(div().w(px(12.0)));
            if viewer.tool == Tool::Text {
                options = options
                    .children(TEXT_SIZES.into_iter().enumerate().map(|(index, choice)| {
                        button(("size", index), format!("{choice:.0}"))
                            .selected(viewer.text_size == choice)
                            .on_click(on(entity, move |v, _, cx| {
                                v.text_size = choice;
                                cx.notify();
                            }))
                    }))
                    .child(
                        button(("bold", 0), "B".into())
                            .selected(viewer.bold)
                            .on_click(on(entity, |v, _, cx| {
                                v.bold = !v.bold;
                                cx.notify();
                            })),
                    )
                    .child(
                        button(("italic", 0), "I".into())
                            .selected(viewer.italic)
                            .on_click(on(entity, |v, _, cx| {
                                v.italic = !v.italic;
                                cx.notify();
                            })),
                    )
                    .child(
                        button(("underline", 0), "U".into())
                            .selected(viewer.underline)
                            .on_click(on(entity, |v, _, cx| {
                                v.underline = !v.underline;
                                cx.notify();
                            })),
                    )
                    .children(Align::ALL.into_iter().enumerate().map(|(index, choice)| {
                        button(("align", index), align_label(choice))
                            .selected(viewer.align == choice)
                            .on_click(on(entity, move |v, _, cx| {
                                v.align = choice;
                                cx.notify();
                            }))
                    }))
                    .child(font_choice(viewer, entity));
            } else if viewer.tool != Tool::Move {
                options =
                    options.children(WIDTHS.into_iter().enumerate().map(|(index, choice)| {
                        button(("width", index), format!("{choice:.0} px"))
                            .selected(viewer.width == choice)
                            .on_click(on(entity, move |v, _, cx| {
                                v.width = choice;
                                cx.notify();
                            }))
                    }));
            }
            options = options.child(div().w(px(12.0))).child(
                Button::new("done", fl!("toolbar-apply"))
                    .kind(ButtonKind::Suggested)
                    .on_click(on(entity, |v, _, cx| v.finish_mode(cx))),
            );
            div()
                .flex()
                .flex_col()
                .child(tools)
                .child(options)
                .children(viewer.picking_color.then(|| color_picker(viewer, entity)))
                .into_any_element()
        }
    }
}

fn align_label(align: Align) -> String {
    match align {
        Align::Left => fl!("text-align-left"),
        Align::Center => fl!("text-align-center"),
        Align::Right => fl!("text-align-right"),
    }
}

fn font_choice(viewer: &Viewer, entity: &Entity<Viewer>) -> Dropdown {
    let labels = std::iter::once(fl!("text-font-default"))
        .chain(viewer.families.iter().cloned())
        .collect();
    let selected = match &viewer.family {
        None => Some(0),
        Some(family) => viewer
            .families
            .iter()
            .position(|each| each == family)
            .map(|index| index + 1),
    };
    let entity = entity.clone();
    Dropdown::new("font", labels, selected, move |index, _, cx| {
        let index = *index;
        entity.update(cx, |v, cx| {
            v.family = index
                .checked_sub(1)
                .and_then(|index| v.families.get(index).cloned());
            cx.notify();
        });
    })
}

fn color_picker(viewer: &Viewer, entity: &Entity<Viewer>) -> gpui::Div {
    let (change, release) = (entity.clone(), entity.clone());
    let picker = ColorPicker::new(
        "annotation-color",
        viewer.hsv,
        move |hsv, _, cx| change.update(cx, |v, cx| v.pick_color(hsv, false, cx)),
        move |hsv, _, cx| release.update(cx, |v, cx| v.pick_color(hsv, true, cx)),
    );
    div()
        .flex()
        .justify_center()
        .pb(px(6.0))
        .child(div().w(px(280.0)).child(picker))
}

fn row_of(label: String, control: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(body(label))
        .child(control)
}

fn panel(viewer: &Viewer, entity: &Entity<Viewer>, open: Panel, cx: &App) -> AnyElement {
    let title = match open {
        Panel::Details => fl!("menu-image-details"),
        Panel::Settings => fl!("settings"),
        Panel::About => fl!("app-name"),
    };
    let content = match open {
        Panel::Details => {
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .children(viewer.nav.current().and_then(|path| {
                    Some(heading(path.file_name()?.to_string_lossy().into_owned()))
                }))
                .children(viewer.details().into_iter().map(|(label, value)| {
                    div()
                        .flex()
                        .flex_col()
                        .child(caption(label))
                        .child(body(value))
                }))
        }
        Panel::Settings => {
            let theme = viewer.config.app_theme;
            let choices = [
                (viewer_config::AppTheme::System, fl!("match-desktop")),
                (viewer_config::AppTheme::Dark, fl!("dark")),
                (viewer_config::AppTheme::Light, fl!("light")),
            ];
            let toggle = entity.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(heading(fl!("appearance")))
                .child(body(fl!("theme")))
                .child(
                    div().flex().flex_wrap().gap(px(4.0)).children(
                        choices
                            .into_iter()
                            .enumerate()
                            .map(|(index, (choice, label))| {
                                Button::new(("theme", index), label)
                                    .selected(theme == choice)
                                    .on_click(on(entity, move |v, _, cx| v.set_theme(choice, cx)))
                            }),
                    ),
                )
                .child(heading(fl!("startup")))
                .child(row_of(
                    fl!("show-navbar"),
                    switch("show-navbar", viewer.config.show_navbar, cx).on_click(
                        move |_, _, cx| {
                            toggle.update(cx, |v, cx| v.toggle_startup_sidebar(cx));
                        },
                    ),
                ))
        }
        Panel::About => about(
            "com.system76.CosmicViewer",
            fl!("app-name").into(),
            env!("CARGO_PKG_VERSION"),
            "GPL-3.0-only",
            [
                (
                    fl!("repository").into(),
                    "https://github.com/pop-os/cosmic-viewer".to_owned(),
                ),
                (
                    fl!("support").into(),
                    "https://github.com/pop-os/cosmic-viewer/issues".to_owned(),
                ),
            ],
            cx,
        )
        .child(caption(fl!("app-description"))),
    };
    let theme = CosmicTheme::get(cx);
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(PANEL))
        .h_full()
        .p(px(12.0))
        .gap(px(12.0))
        .border_l_1()
        .border_color(rgba(theme.background(false).divider))
        .child(row_of(
            title,
            cosmic_gpui::icon_button("close-panel", "window-close-symbolic", "×", cx).on_click(on(
                entity,
                |v, _, cx| {
                    v.panel = None;
                    cx.notify();
                },
            )),
        ))
        .child(cosmic_gpui::scroll("panel", content))
        .into_any_element()
}

fn modal(content: gpui::Div, cx: &App) -> AnyElement {
    let mut shade = rgba(CosmicTheme::get(cx).background(false).base);
    shade.a = 0.75;
    div()
        .id("modal")
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(shade)
        .occlude()
        .child(
            card(cx)
                .w(px(520.0))
                .max_w_full()
                .p(px(24.0))
                .gap(px(12.0))
                .child(content.flex().flex_col().gap(px(12.0))),
        )
        .into_any_element()
}

fn dialog(viewer: &Viewer, entity: &Entity<Viewer>, cx: &App) -> Option<AnyElement> {
    let content = match viewer.dialog.as_ref()? {
        Dialog::Unsaved(_) => div()
            .child(title4(fl!("unsaved-dialog-title")))
            .child(body(fl!("unsaved-dialog-body")))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        Button::new("unsaved-cancel", fl!("unsaved-cancel"))
                            .kind(ButtonKind::Text)
                            .on_click(on(entity, |v, _, cx| {
                                v.dialog = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("unsaved-discard", fl!("unsaved-discard"))
                            .kind(ButtonKind::Destructive)
                            .on_click(on(entity, |v, window, cx| v.discard(window, cx))),
                    )
                    .child(
                        Button::new("unsaved-save-as", fl!("unsaved-save-as"))
                            .on_click(on(entity, |v, window, cx| v.save_as(window, cx))),
                    )
                    .child(
                        Button::new("unsaved-save", fl!("unsaved-save"))
                            .kind(ButtonKind::Suggested)
                            .on_click(on(entity, |v, window, cx| v.save(window, cx))),
                    ),
            ),
        Dialog::Wallpaper(outputs) => {
            let path = viewer.nav.current().cloned()?;
            let choice = |index: usize, label: String, output: Option<String>| {
                let path = path.clone();
                Button::new(("wallpaper", index), label).on_click(on(entity, move |v, _, cx| {
                    v.set_wallpaper_on(&path, output.as_deref(), cx)
                }))
            };
            div()
                .child(title4(fl!("wallpaper-dialog-title")))
                .child(choice(0, fl!("wallpaper-all-displays"), None))
                .children(
                    outputs.iter().enumerate().map(|(index, output)| {
                        choice(index + 1, output.clone(), Some(output.clone()))
                    }),
                )
                .child(
                    Button::new("wallpaper-cancel", fl!("wallpaper-cancel"))
                        .kind(ButtonKind::Text)
                        .on_click(on(entity, |v, _, cx| {
                            v.dialog = None;
                            cx.notify();
                        })),
                )
        }
    };
    Some(modal(content, cx))
}

fn toast(viewer: &Viewer, entity: &Entity<Viewer>, cx: &App) -> Option<AnyElement> {
    let toast = viewer.toast.as_ref()?;
    let undo = (!toast.trashed.is_empty()).then(|| {
        Button::new("undo-trash", fl!("toast-undo"))
            .on_click(on(entity, |v, _, cx| v.undo_trash(cx)))
    });
    Some(
        div()
            .absolute()
            .bottom(px(64.0))
            .left_0()
            .w_full()
            .flex()
            .justify_center()
            .child(
                card(cx)
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(16.0))
                    .py(px(8.0))
                    .max_w(px(560.0))
                    .occlude()
                    .child(body(toast.message.clone()))
                    .children(undo)
                    .child(
                        cosmic_gpui::icon_button("close-toast", "window-close-symbolic", "×", cx)
                            .on_click(on(entity, |v, _, cx| {
                                v.toast = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element(),
    )
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Keys must still arrive after whatever had focus is gone.
        // The text box takes the focus before it is first drawn.
        if self.text_at.is_none() && !self.focus.contains_focused(window, cx) {
            window.focus(&self.focus, cx);
        }
        let entity = cx.entity();
        let title = self
            .nav
            .current()
            .and_then(|path| path.file_name())
            .map_or_else(
                || fl!("app-name"),
                |name| format!("{} - {}", name.to_string_lossy(), fl!("app-name")),
            );
        window.set_window_title(&title);
        let fullscreen = window.is_fullscreen();
        let this: &Viewer = self;

        let arrow = |id: &'static str, name: &str, fallback, by: isize| {
            div().flex().flex_none().items_center().child(
                cosmic_gpui::icon_button(id, name, fallback, cx)
                    .on_click(on(&entity, move |v, window, cx| v.step(by, window, cx))),
            )
        };
        let message = if let Some(error) = &this.error {
            Some(body(error.clone()).into_any_element())
        } else if this.picture.is_some() {
            None
        } else if this.loading.is_some() {
            let accent = rgba(CosmicTheme::get(cx).accent_color());
            Some(spinner("loading", accent).into_any_element())
        } else {
            Some(body("No image selected").into_any_element())
        };
        let arrows = !this.show_sidebar && this.nav.total() > 1;
        let stage = div()
            .flex_1()
            .min_h_0()
            .flex()
            .when(arrows, |stage| {
                stage.child(arrow("previous", "go-previous-symbolic", "‹", -1))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(picture_canvas(&entity))
                    .children(message.map(|message| {
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(message)
                    }))
                    .children(text_entry(this, &entity, cx)),
            )
            .when(arrows, |stage| {
                stage.child(arrow("next", "go-next-symbolic", "›", 1))
            });

        let row = div()
            .flex_1()
            .min_h_0()
            .flex()
            .when(
                this.show_sidebar && this.nav.total() > 0 && !fullscreen,
                |row| row.child(sidebar(this, &entity, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(stage)
                    .child(toolbar(this, &entity, cx)),
            )
            .children(this.panel.map(|open| panel(this, &entity, open, cx)));

        let header = (!fullscreen).then(|| {
            let toggle = cosmic_gpui::icon_button("sidebar", "open-menu-symbolic", "☰", cx)
                .on_click(on(&entity, |v, _, cx| {
                    v.show_sidebar = !v.show_sidebar;
                    cx.notify();
                }));
            let start = div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(toggle)
                .child(menu_bar(&this.menu, menus(this), window, cx));
            header_bar(title.clone(), start, div(), window, cx)
        });

        let root = window_frame(cx)
            .key_context("Viewer")
            .track_focus(&this.focus)
            .children(header)
            .child(row)
            .children(toast(this, &entity, cx))
            .children(context_menu(&this.context, context_entries(), window, cx))
            .children(dialog(this, &entity, cx))
            .children(resize_edges(window));
        actions::handle(root, cx)
    }
}
