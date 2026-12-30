//! Lucide SVG icons (assets/icons, ISC) embedded in the binary, and the asset source serving them.

use std::borrow::Cow;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AssetSource, Div, ElementId, Rems, SharedString, Stateful, Svg,
    Transformation, div, percentage, prelude::*, rgb, svg,
};

use crate::theme::Theme;

const SIZE: Rems = Rems(0.875);
const BUTTON_GROUP: &str = "icon-button";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    ArrowUp,
    Plus,
    Close,
    Copy,
    Check,
    Archive,
    ArchiveRestore,
    ChevronDown,
    ChevronRight,
    ChevronUp,
    UnfoldVertical,
    CollapseAll,
    ExpandAll,
    Search,
    Send,
    Comment,
    Review,
    Trash,
    Grow,
    Shrink,
    Columns,
    Bot,
    Folder,
    GitBranch,
    GitMerge,
    History,
    MoreVertical,
    SidebarOpen,
    SidebarClose,
    Error,
    Warning,
    Info,
    ExternalLink,
    Board,
    Edit,
    Settings,
    Bell,
    Terminal,
    Diff,
    File,
    Preview,
    Code,
    Hide,
    Notes,
    Config,
    Task,
    Tasks,
    Pause,
    Play,
    GitRepo,
    Tab,
    Run,
    Ticket,
    GitPullRequest,
    Refresh,
    Generate,
    Loader,
    ChevronLeft,
    List,
    Route,
    Stop,
    Layers,
    Link,
    Chain,
    Pull,
    Canvas,
    Menu,
    ZoomIn,
    ZoomOut,
    LayoutGrid,
    Scan,
    AlignLeft,
    AlignTop,
    AlignCenterX,
    AlignCenterY,
    DistributeX,
    DistributeY,
    Expand,
    Collapse,
    Follow,
    ClearContext,
    CompactContext,
}

// Asset path and contents per icon; `include_bytes!` keeps the app a single binary.
const ICONS: &[(Icon, &str, &[u8])] = &[
    (
        Icon::Plus,
        "icons/plus.svg",
        include_bytes!("../assets/icons/plus.svg"),
    ),
    (
        Icon::Close,
        "icons/x.svg",
        include_bytes!("../assets/icons/x.svg"),
    ),
    (
        Icon::Copy,
        "icons/copy.svg",
        include_bytes!("../assets/icons/copy.svg"),
    ),
    (
        Icon::ArrowUp,
        "icons/arrow-up.svg",
        include_bytes!("../assets/icons/arrow-up.svg"),
    ),
    (
        Icon::Check,
        "icons/check.svg",
        include_bytes!("../assets/icons/check.svg"),
    ),
    (
        Icon::Archive,
        "icons/archive.svg",
        include_bytes!("../assets/icons/archive.svg"),
    ),
    (
        Icon::ArchiveRestore,
        "icons/archive-restore.svg",
        include_bytes!("../assets/icons/archive-restore.svg"),
    ),
    (
        Icon::ChevronDown,
        "icons/chevron-down.svg",
        include_bytes!("../assets/icons/chevron-down.svg"),
    ),
    (
        Icon::ChevronRight,
        "icons/chevron-right.svg",
        include_bytes!("../assets/icons/chevron-right.svg"),
    ),
    (
        Icon::ChevronUp,
        "icons/chevron-up.svg",
        include_bytes!("../assets/icons/chevron-up.svg"),
    ),
    (
        Icon::UnfoldVertical,
        "icons/unfold-vertical.svg",
        include_bytes!("../assets/icons/unfold-vertical.svg"),
    ),
    (
        Icon::CollapseAll,
        "icons/chevrons-down-up.svg",
        include_bytes!("../assets/icons/chevrons-down-up.svg"),
    ),
    (
        Icon::ExpandAll,
        "icons/chevrons-up-down.svg",
        include_bytes!("../assets/icons/chevrons-up-down.svg"),
    ),
    (
        Icon::Search,
        "icons/search.svg",
        include_bytes!("../assets/icons/search.svg"),
    ),
    (
        Icon::Send,
        "icons/send-horizontal.svg",
        include_bytes!("../assets/icons/send-horizontal.svg"),
    ),
    (
        Icon::Comment,
        "icons/message-square-plus.svg",
        include_bytes!("../assets/icons/message-square-plus.svg"),
    ),
    (
        Icon::Review,
        "icons/message-square.svg",
        include_bytes!("../assets/icons/message-square.svg"),
    ),
    (
        Icon::Trash,
        "icons/trash-2.svg",
        include_bytes!("../assets/icons/trash-2.svg"),
    ),
    (
        Icon::Grow,
        "icons/unfold-horizontal.svg",
        include_bytes!("../assets/icons/unfold-horizontal.svg"),
    ),
    (
        Icon::Shrink,
        "icons/fold-horizontal.svg",
        include_bytes!("../assets/icons/fold-horizontal.svg"),
    ),
    (
        Icon::Columns,
        "icons/columns-3.svg",
        include_bytes!("../assets/icons/columns-3.svg"),
    ),
    (
        Icon::Settings,
        "icons/settings.svg",
        include_bytes!("../assets/icons/settings.svg"),
    ),
    (
        Icon::Bell,
        "icons/bell.svg",
        include_bytes!("../assets/icons/bell.svg"),
    ),
    (
        Icon::Bot,
        "icons/bot.svg",
        include_bytes!("../assets/icons/bot.svg"),
    ),
    (
        Icon::Folder,
        "icons/folder-open.svg",
        include_bytes!("../assets/icons/folder-open.svg"),
    ),
    (
        Icon::GitBranch,
        "icons/git-branch.svg",
        include_bytes!("../assets/icons/git-branch.svg"),
    ),
    (
        Icon::GitMerge,
        "icons/git-merge.svg",
        include_bytes!("../assets/icons/git-merge.svg"),
    ),
    (
        Icon::Pull,
        "icons/arrow-down-to-line.svg",
        include_bytes!("../assets/icons/arrow-down-to-line.svg"),
    ),
    (
        Icon::History,
        "icons/history.svg",
        include_bytes!("../assets/icons/history.svg"),
    ),
    (
        Icon::MoreVertical,
        "icons/ellipsis-vertical.svg",
        include_bytes!("../assets/icons/ellipsis-vertical.svg"),
    ),
    (
        Icon::SidebarOpen,
        "icons/panel-left-open.svg",
        include_bytes!("../assets/icons/panel-left-open.svg"),
    ),
    (
        Icon::SidebarClose,
        "icons/panel-left-close.svg",
        include_bytes!("../assets/icons/panel-left-close.svg"),
    ),
    (
        Icon::Error,
        "icons/circle-x.svg",
        include_bytes!("../assets/icons/circle-x.svg"),
    ),
    (
        Icon::Warning,
        "icons/triangle-alert.svg",
        include_bytes!("../assets/icons/triangle-alert.svg"),
    ),
    (
        Icon::Info,
        "icons/info.svg",
        include_bytes!("../assets/icons/info.svg"),
    ),
    (
        Icon::ExternalLink,
        "icons/external-link.svg",
        include_bytes!("../assets/icons/external-link.svg"),
    ),
    (
        Icon::Board,
        "icons/square-kanban.svg",
        include_bytes!("../assets/icons/square-kanban.svg"),
    ),
    (
        Icon::Edit,
        "icons/pencil.svg",
        include_bytes!("../assets/icons/pencil.svg"),
    ),
    (
        Icon::Terminal,
        "icons/square-terminal.svg",
        include_bytes!("../assets/icons/square-terminal.svg"),
    ),
    (
        Icon::Diff,
        "icons/file-diff.svg",
        include_bytes!("../assets/icons/file-diff.svg"),
    ),
    (
        Icon::File,
        "icons/file-text.svg",
        include_bytes!("../assets/icons/file-text.svg"),
    ),
    (
        Icon::Preview,
        "icons/book-open.svg",
        include_bytes!("../assets/icons/book-open.svg"),
    ),
    (
        Icon::Code,
        "icons/code.svg",
        include_bytes!("../assets/icons/code.svg"),
    ),
    (
        Icon::Hide,
        "icons/eye-off.svg",
        include_bytes!("../assets/icons/eye-off.svg"),
    ),
    (
        Icon::Notes,
        "icons/notebook-pen.svg",
        include_bytes!("../assets/icons/notebook-pen.svg"),
    ),
    (
        Icon::Config,
        "icons/file-cog.svg",
        include_bytes!("../assets/icons/file-cog.svg"),
    ),
    (
        Icon::Task,
        "icons/clipboard-list.svg",
        include_bytes!("../assets/icons/clipboard-list.svg"),
    ),
    (
        Icon::Tasks,
        "icons/list-todo.svg",
        include_bytes!("../assets/icons/list-todo.svg"),
    ),
    (
        Icon::Pause,
        "icons/pause.svg",
        include_bytes!("../assets/icons/pause.svg"),
    ),
    (
        Icon::Play,
        "icons/play.svg",
        include_bytes!("../assets/icons/play.svg"),
    ),
    (
        Icon::GitRepo,
        "icons/folder-git-2.svg",
        include_bytes!("../assets/icons/folder-git-2.svg"),
    ),
    (
        Icon::Tab,
        "icons/app-window.svg",
        include_bytes!("../assets/icons/app-window.svg"),
    ),
    (
        Icon::Run,
        "icons/rocket.svg",
        include_bytes!("../assets/icons/rocket.svg"),
    ),
    (
        Icon::Ticket,
        "icons/ticket.svg",
        include_bytes!("../assets/icons/ticket.svg"),
    ),
    (
        Icon::GitPullRequest,
        "icons/git-pull-request.svg",
        include_bytes!("../assets/icons/git-pull-request.svg"),
    ),
    (
        Icon::Refresh,
        "icons/refresh-cw.svg",
        include_bytes!("../assets/icons/refresh-cw.svg"),
    ),
    (
        Icon::Generate,
        "icons/sparkles.svg",
        include_bytes!("../assets/icons/sparkles.svg"),
    ),
    (
        Icon::Loader,
        "icons/loader-circle.svg",
        include_bytes!("../assets/icons/loader-circle.svg"),
    ),
    (
        Icon::ChevronLeft,
        "icons/chevron-left.svg",
        include_bytes!("../assets/icons/chevron-left.svg"),
    ),
    (
        Icon::List,
        "icons/list.svg",
        include_bytes!("../assets/icons/list.svg"),
    ),
    (
        Icon::Route,
        "icons/route.svg",
        include_bytes!("../assets/icons/route.svg"),
    ),
    (
        Icon::Layers,
        "icons/layers.svg",
        include_bytes!("../assets/icons/layers.svg"),
    ),
    (
        Icon::Link,
        "icons/link.svg",
        include_bytes!("../assets/icons/link.svg"),
    ),
    (
        Icon::Chain,
        "icons/workflow.svg",
        include_bytes!("../assets/icons/workflow.svg"),
    ),
    (
        Icon::Canvas,
        "icons/waypoints.svg",
        include_bytes!("../assets/icons/waypoints.svg"),
    ),
    (
        Icon::Menu,
        "icons/menu.svg",
        include_bytes!("../assets/icons/menu.svg"),
    ),
    (
        Icon::ZoomIn,
        "icons/zoom-in.svg",
        include_bytes!("../assets/icons/zoom-in.svg"),
    ),
    (
        Icon::ZoomOut,
        "icons/zoom-out.svg",
        include_bytes!("../assets/icons/zoom-out.svg"),
    ),
    (
        Icon::LayoutGrid,
        "icons/layout-grid.svg",
        include_bytes!("../assets/icons/layout-grid.svg"),
    ),
    (
        Icon::Scan,
        "icons/scan.svg",
        include_bytes!("../assets/icons/scan.svg"),
    ),
    (
        Icon::Stop,
        "icons/square.svg",
        include_bytes!("../assets/icons/square.svg"),
    ),
    (
        Icon::AlignLeft,
        "icons/align-start-vertical.svg",
        include_bytes!("../assets/icons/align-start-vertical.svg"),
    ),
    (
        Icon::AlignTop,
        "icons/align-start-horizontal.svg",
        include_bytes!("../assets/icons/align-start-horizontal.svg"),
    ),
    (
        Icon::AlignCenterX,
        "icons/align-center-vertical.svg",
        include_bytes!("../assets/icons/align-center-vertical.svg"),
    ),
    (
        Icon::AlignCenterY,
        "icons/align-center-horizontal.svg",
        include_bytes!("../assets/icons/align-center-horizontal.svg"),
    ),
    (
        Icon::DistributeX,
        "icons/align-horizontal-distribute-center.svg",
        include_bytes!("../assets/icons/align-horizontal-distribute-center.svg"),
    ),
    (
        Icon::DistributeY,
        "icons/align-vertical-distribute-center.svg",
        include_bytes!("../assets/icons/align-vertical-distribute-center.svg"),
    ),
    (
        Icon::Expand,
        "icons/maximize-2.svg",
        include_bytes!("../assets/icons/maximize-2.svg"),
    ),
    (
        Icon::Collapse,
        "icons/minimize-2.svg",
        include_bytes!("../assets/icons/minimize-2.svg"),
    ),
    (
        Icon::Follow,
        "icons/locate-fixed.svg",
        include_bytes!("../assets/icons/locate-fixed.svg"),
    ),
    (
        Icon::ClearContext,
        "icons/eraser.svg",
        include_bytes!("../assets/icons/eraser.svg"),
    ),
    (
        Icon::CompactContext,
        "icons/fold-vertical.svg",
        include_bytes!("../assets/icons/fold-vertical.svg"),
    ),
];

impl Icon {
    fn path(self) -> &'static str {
        ICONS
            .iter()
            .find(|(icon, _, _)| *icon == self)
            .map(|(_, path, _)| *path)
            .expect("every icon is listed in ICONS")
    }
}

/// An icon element. gpui only paints an svg that has its own `text_color`, so callers must set one.
pub fn icon(icon: Icon) -> Svg {
    svg().path(icon.path()).size(SIZE).flex_none()
}

/// The loader icon turning, for work in progress; `color` as in `icon`.
pub fn spinner(color: u32) -> impl IntoElement {
    icon(Icon::Loader).text_color(rgb(color)).with_animation(
        "spinner",
        Animation::new(Duration::from_secs(1)).repeat(),
        |svg, delta| svg.with_transformation(Transformation::rotate(percentage(delta))),
    )
}

/// Clickable icon with a hover background; the icon brightens on hover. Callers add the
/// tooltip and click handler.
pub fn icon_button(
    id: impl Into<ElementId>,
    which: Icon,
    color: u32,
    theme: &Theme,
) -> Stateful<Div> {
    let hover_color = theme.text;
    div()
        .id(id)
        .group(BUTTON_GROUP)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .p_0p5()
        .rounded_sm()
        .cursor_pointer()
        .hover(|style| style.bg(rgb(theme.border)))
        .child(
            icon(which)
                .text_color(rgb(color))
                .group_hover(BUTTON_GROUP, |style| style.text_color(rgb(hover_color))),
        )
}

/// Serves the embedded icons to gpui; registered in `main`.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(_, icon_path, _)| *icon_path == path)
            .map(|(_, _, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(_, icon_path, _)| icon_path.starts_with(path))
            .map(|(_, icon_path, _)| (*icon_path).into())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_loads_as_svg() {
        for (icon, path, _) in ICONS {
            assert_eq!(icon.path(), *path);
            let bytes = Assets.load(path).unwrap().unwrap();
            let text = std::str::from_utf8(&bytes).unwrap();
            assert!(text.contains("<svg"), "{path} is not an svg");
        }
        assert!(Assets.load("icons/missing.svg").unwrap().is_none());
    }
}
