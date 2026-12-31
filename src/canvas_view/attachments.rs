//! Files on Claude and agent nodes: the images a prompt was sent with, the files dropped on the
//! node going with the next prompt, and an image's preview over the canvas.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, ImageFormat, ImageSource, InteractiveElement, IntoElement,
    MouseButton, ObjectFit, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    StyledImage, Window, div, img, relative, rems, rgb, rgba,
};

use super::CanvasView;
use crate::canvas::Item;
use crate::icon::{Icon, icon, icon_button};
use crate::markdown_view::OpenFile;
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::transcript;

// A thumbnail's height and widest width, in rems.
const THUMB_H: f32 = 2.5;
const THUMB_MAX_W: f32 = 5.;

/// An image shown big over the canvas: a dropped file's or one a prompt was sent with.
#[derive(Clone)]
pub(super) struct Preview {
    pub source: ImageSource,
    pub name: String,
}

/// gpui's images of the transcript's, made once: by the bytes' `Arc`, which the entry keeps
/// alive so its address isn't reused; dropped once the transcript lets go of them.
#[derive(Default)]
pub(super) struct Images(HashMap<*const Vec<u8>, Made>);

// The transcript's bytes, and gpui's image of them.
type Made = (Arc<Vec<u8>>, Arc<gpui::Image>);

impl Images {
    fn get(&mut self, image: &transcript::Image) -> Option<Arc<gpui::Image>> {
        let format = ImageFormat::from_mime_type(&image.media_type)?;
        let key = Arc::as_ptr(&image.data);
        let (_, made) = self.0.entry(key).or_insert_with(|| {
            let made = gpui::Image::from_bytes(format, (*image.data).clone());
            (image.data.clone(), Arc::new(made))
        });
        Some(made.clone())
    }

    fn prune(&mut self) {
        self.0.retain(|_, (data, _)| Arc::strong_count(data) > 1);
    }
}

/// Whether `path` is an image gpui shows, by its extension.
pub fn is_image(path: &Path) -> bool {
    let ext = (path.extension().and_then(|ext| ext.to_str())).map(str::to_ascii_lowercase);
    matches!(
        ext.as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "svg")
    )
}

fn file_name(path: &Path) -> String {
    (path.file_name()).map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

impl CanvasView {
    /// The images prompt `turn` of `prefix`'s node was sent with, as thumbnails opening their
    /// preview; `None` without any.
    pub(super) fn render_turn_images(
        &mut self,
        prefix: &str,
        images: &[transcript::Image],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.images.prune();
        let made: Vec<_> = images
            .iter()
            .filter_map(|image| self.images.get(image))
            .collect();
        if made.is_empty() {
            return None;
        }
        let theme = Theme::get(cx);
        let selector = format!("{prefix}-images");
        let mut row = div()
            .debug_selector(move || selector)
            .flex()
            .flex_none()
            .flex_wrap()
            .gap_1p5();
        for (ix, image) in made.into_iter().enumerate() {
            let preview = Preview {
                source: image.into(),
                name: format!("Image #{}", ix + 1),
            };
            row = row.child(self.thumbnail(&format!("{prefix}-image-{ix}"), preview, &theme, cx));
        }
        Some(row.into_any_element())
    }

    /// The files dropped on node `from` (`prefix`'s), pasted into its Claude's terminal and
    /// going with its next prompt, under a line saying so.
    pub(super) fn render_dropped(
        &self,
        prefix: &str,
        from: &Item,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let files = self.render_files(&format!("{prefix}-dropped"), from, paths, None, cx)?;
        let theme = Theme::get(cx);
        let selector = format!("{prefix}-dropped");
        Some(
            div()
                .debug_selector(move || selector)
                .flex()
                .flex_none()
                .flex_col()
                .gap_1()
                .text_xs()
                .child(
                    div()
                        .text_color(rgb(theme.text_muted))
                        .child("Attached, sent with your next message"),
                )
                .child(files)
                .into_any_element(),
        )
    }

    /// Files as a row (`prefix-<ix>` each): images as thumbnails opening their preview, other
    /// files as chips opening them in a File panel next to node `from`. With `removable`
    /// (Claude node `id`'s box), each has an × taking it off its box.
    pub(super) fn render_files(
        &self,
        prefix: &str,
        from: &Item,
        paths: &[PathBuf],
        removable: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if paths.is_empty() {
            return None;
        }
        let theme = Theme::get(cx);
        let open_file = self.open_file_from(from);
        let mut files = div().flex().flex_wrap().items_center().gap_2();
        for (ix, path) in paths.iter().enumerate() {
            let id = format!("{prefix}-{ix}");
            let name = file_name(path);
            let remove = removable.map(|claude| {
                let selector = format!("{id}-remove");
                icon_button(
                    SharedString::from(selector.clone()),
                    Icon::Close,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(move || selector)
                .flex_none()
                .rounded_full()
                .bg(rgb(theme.header))
                .tooltip(Tooltip::text(format!("Remove {name}")))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.claude_unattach(claude, ix, cx);
                }))
            });
            if is_image(path) {
                let preview = Preview {
                    source: path.clone().into(),
                    name: name.clone(),
                };
                // Its × over its top right corner, outside the clipped thumbnail.
                files = files.child(
                    div()
                        .relative()
                        .flex_none()
                        .child(self.thumbnail(&id, preview, &theme, cx))
                        .children(remove.map(|remove| {
                            div()
                                .absolute()
                                .top(rems(-0.375))
                                .right(rems(-0.375))
                                .child(remove)
                        })),
                );
                continue;
            }
            let (open_file, path) = (open_file.clone(), path.clone());
            let tip = path.display().to_string();
            files = files.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_0p5()
                    .child(
                        div()
                            .id(SharedString::from(id.clone()))
                            .debug_selector(move || id)
                            .flex()
                            .items_center()
                            .gap_1()
                            .h(rems(1.5))
                            .px_1p5()
                            .max_w(rems(12.))
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(theme.border))
                            .bg(rgb(theme.button))
                            .hover(|style| style.bg(rgb(theme.button_hover)))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(rgb(theme.text))
                            .tooltip(Tooltip::text(tip))
                            // Not a press on the node: no drag.
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                open_file(path.clone(), None, window, cx);
                            })
                            .child(icon(Icon::File).text_color(rgb(theme.text_muted)))
                            .child(div().min_w_0().truncate().child(name)),
                    )
                    .children(remove),
            );
        }
        Some(files.into_any_element())
    }

    /// An image's thumbnail, opening its preview on a click.
    fn thumbnail(
        &self,
        id: &str,
        preview: Preview,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selector = id.to_string();
        let tip = format!("{} (click to preview)", preview.name);
        div()
            .id(SharedString::from(id.to_string()))
            .debug_selector(move || selector)
            .flex_none()
            .h(rems(THUMB_H))
            .max_w(rems(THUMB_MAX_W))
            .overflow_hidden()
            .rounded_sm()
            .border_1()
            .border_color(rgb(theme.border))
            .hover(|style| style.border_color(rgb(theme.accent)))
            .cursor_pointer()
            .tooltip(Tooltip::text(tip))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                img(preview.source.clone())
                    .h_full()
                    .max_w(rems(THUMB_MAX_W))
                    .object_fit(ObjectFit::Cover),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.preview = Some(preview.clone());
                cx.notify();
            }))
            .into_any_element()
    }

    /// Opens a file in a File panel next to node `from`.
    fn open_file_from(&self, from: &Item) -> OpenFile {
        let (workspace, from) = (self.workspace.clone(), from.clone());
        Rc::new(move |path, lines, window: &mut Window, cx: &mut App| {
            let _ = workspace.update(cx, |ws, cx| {
                ws.canvas_open_from(from.clone(), |ws| {
                    ws.open_file(path, lines, window, cx);
                });
            });
        })
    }

    /// The name of the image previewed over the canvas (tests).
    pub fn previewing(&self) -> Option<String> {
        self.preview.as_ref().map(|preview| preview.name.clone())
    }

    /// The image previewed, big over the canvas; a click anywhere or Esc closes it.
    pub(super) fn render_preview(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let preview = self.preview.clone()?;
        let theme = Theme::get(cx);
        Some(
            div()
                .id("canvas-preview")
                .debug_selector(|| "canvas-preview".into())
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .p_8()
                .bg(rgba((theme.background << 8) | 0xdd))
                .occlude()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.preview = None;
                        cx.notify();
                    }),
                )
                .child(
                    img(preview.source)
                        .flex_1()
                        .min_h_0()
                        .w(relative(1.))
                        .object_fit(ObjectFit::Contain),
                )
                .child(
                    div()
                        .flex_none()
                        .text_sm()
                        .text_color(rgb(theme.text_muted))
                        .child(format!("{} · click or Esc to close", preview.name)),
                )
                .into_any_element(),
        )
    }
}
