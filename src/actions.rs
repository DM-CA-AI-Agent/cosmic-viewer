//! Commands, their keyboard shortcuts and what carries them out.

use gpui::{Context, Div, KeyBinding, actions, prelude::*};

use crate::app::{Leave, Mode, Panel, Viewer};
use crate::viewport::Zoom;

actions!(
    viewer,
    [
        OpenFile,
        OpenFolder,
        OpenContaining,
        Save,
        SaveAs,
        SetWallpaper,
        Trash,
        Quit,
        Undo,
        Redo,
        Revert,
        CopyImage,
        CopyPath,
        RotateLeft,
        RotateRight,
        ZoomIn,
        ZoomOut,
        Fit,
        ActualSize,
        Fill,
        Fullscreen,
        Details,
        Settings,
        About,
        Previous,
        Next,
        First,
        Last,
        Dismiss,
        Confirm,
    ]
);

pub fn bind_keys(cx: &mut gpui::App) {
    macro_rules! bind {
        ($($keys:literal => $action:ident),* $(,)?) => {
            cx.bind_keys([$(KeyBinding::new($keys, $action, Some("Viewer"))),*]);
        };
    }
    // The shortcuts of the libcosmic app, plus the keys for browsing.
    bind!(
        "ctrl-o" => OpenFile,
        "ctrl-shift-o" => OpenFolder,
        "ctrl-s" => Save,
        "ctrl-shift-s" => SaveAs,
        "ctrl-q" => Quit,
        "ctrl-space" => Details,
        "ctrl-0" => Fit,
        "ctrl-1" => ActualSize,
        "ctrl-2" => Fill,
        "ctrl-shift-f" => Fullscreen,
        "f11" => Fullscreen,
        "ctrl-=" => ZoomIn,
        "ctrl-+" => ZoomIn,
        "ctrl--" => ZoomOut,
        "ctrl-z" => Undo,
        "ctrl-y" => Redo,
        "ctrl-shift-z" => Revert,
        "ctrl-c" => CopyImage,
        "ctrl-shift-c" => CopyImage,
        "ctrl-r" => RotateRight,
        "ctrl-shift-r" => RotateLeft,
        "ctrl-," => Settings,
        "left" => Previous,
        "right" => Next,
        "home" => First,
        "end" => Last,
        "delete" => Trash,
        "escape" => Dismiss,
        "enter" => Confirm,
    );
}

pub fn handle(root: Div, cx: &mut Context<Viewer>) -> Div {
    macro_rules! on {
        ($div:expr, $action:ident, |$v:ident, $window:ident, $cx:ident| $body:expr) => {
            $div.on_action(cx.listener(|$v: &mut Viewer, _: &$action, $window, $cx| {
                // A question on screen is answered first.
                if $v.dialog.is_none() {
                    $body;
                }
            }))
        };
    }
    let root = on!(root, OpenFile, |v, w, cx| v.leave(
        Leave::OpenDialog { folders: false },
        w,
        cx
    ));
    let root = on!(root, OpenFolder, |v, w, cx| v.leave(
        Leave::OpenDialog { folders: true },
        w,
        cx
    ));
    let root = on!(root, OpenContaining, |v, _w, cx| v.open_containing(cx));
    let root = on!(root, Save, |v, w, cx| v.save(w, cx));
    let root = on!(root, SaveAs, |v, w, cx| v.save_as(w, cx));
    let root = on!(root, SetWallpaper, |v, _w, cx| v.set_wallpaper(cx));
    let root = on!(root, Trash, |v, _w, cx| if matches!(v.mode, Mode::Browse) {
        v.trash(cx)
    });
    let root = on!(root, Quit, |v, w, cx| v.leave(Leave::Close, w, cx));
    let root = on!(root, Undo, |v, _w, cx| v.undo(cx));
    let root = on!(root, Redo, |v, _w, cx| v.redo(cx));
    let root = on!(root, Revert, |v, _w, cx| v.revert(cx));
    let root = on!(root, CopyImage, |v, _w, cx| v.copy_image(cx));
    let root = on!(root, CopyPath, |v, _w, cx| v.copy_path(cx));
    let root = on!(root, RotateLeft, |v, _w, cx| v.rotate(true, cx));
    let root = on!(root, RotateRight, |v, _w, cx| v.rotate(false, cx));
    let root = on!(root, ZoomIn, |v, _w, cx| v.zoom(1.25, None, cx));
    let root = on!(root, ZoomOut, |v, _w, cx| v.zoom(1.0 / 1.25, None, cx));
    let root = on!(root, Fit, |v, _w, cx| v.set_zoom(Zoom::Fit, cx));
    let root = on!(root, ActualSize, |v, _w, cx| v
        .set_zoom(Zoom::Scale(1.0), cx));
    let root = on!(root, Fill, |v, _w, cx| v.set_zoom(Zoom::Fill, cx));
    let root = on!(root, Fullscreen, |v, w, _cx| {
        let _ = v;
        w.toggle_fullscreen()
    });
    let root = on!(root, Details, |v, _w, cx| {
        v.panel = (v.panel != Some(Panel::Details)).then_some(Panel::Details);
        cx.notify()
    });
    let root = on!(root, Settings, |v, _w, cx| {
        v.panel = (v.panel != Some(Panel::Settings)).then_some(Panel::Settings);
        cx.notify()
    });
    let root = on!(root, About, |v, _w, cx| {
        v.panel = (v.panel != Some(Panel::About)).then_some(Panel::About);
        cx.notify()
    });
    let root = on!(
        root,
        Previous,
        |v, w, cx| if matches!(v.mode, Mode::Browse) {
            v.step(-1, w, cx)
        }
    );
    let root = on!(root, Next, |v, w, cx| if matches!(v.mode, Mode::Browse) {
        v.step(1, w, cx)
    });
    let root = on!(root, First, |v, w, cx| if matches!(v.mode, Mode::Browse) {
        v.step(isize::MIN, w, cx)
    });
    let root = on!(root, Last, |v, w, cx| if matches!(v.mode, Mode::Browse) {
        v.step(isize::MAX, w, cx)
    });
    let root = on!(root, Confirm, |v, _w, cx| match v.mode {
        Mode::Crop { .. } => v.apply_crop(cx),
        Mode::Markup => v.place_text(cx),
        Mode::Browse => {}
    });
    // Escape backs out of the innermost thing, the question included.
    root.on_action(cx.listener(|v: &mut Viewer, _: &Dismiss, window, cx| {
        if v.context.read(cx).is_open() {
            v.context.update(cx, |menu, cx| menu.close(cx));
        } else if v.menu.read(cx).is_open() {
            v.menu.update(cx, |menu, cx| menu.close(cx));
        } else if v.dialog.take().is_some() {
        } else if v.text_at.take().is_some() {
            v.text_input.update(cx, |input, cx| input.clear(cx));
        } else if v.drag.take().is_some() {
        } else if !matches!(v.mode, Mode::Browse) {
            v.finish_mode(cx);
        } else if v.panel.take().is_some() {
        } else if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        cx.notify();
    }))
}
