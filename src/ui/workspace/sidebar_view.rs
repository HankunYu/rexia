//! The sidebar's contents as a cached view. A window that redraws because a terminal drew
//! replays the sidebar as it last drew; it draws again whenever the workspace changes.
use super::Workspace;
use crate::ui::theme::Theme;
use gpui::{
    AnyElement, Bounds, Context, Entity, IntoElement, ParentElement, Pixels, Render, Styled,
    Subscription, WeakEntity, Window, div,
};
use std::collections::HashMap;

pub struct SidebarView {
    workspace: WeakEntity<Workspace>,
    _changes: Subscription,
}

impl SidebarView {
    pub fn new(workspace: &Entity<Workspace>, cx: &mut Context<Self>) -> Self {
        Self {
            workspace: workspace.downgrade(),
            _changes: cx.observe(workspace, |_, _, cx| cx.notify()),
        }
    }
}

impl Render for SidebarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.workspace
            .update(cx, |ws, cx| ws.draw_sidebar(window, cx))
            .unwrap_or_else(|_| gpui::Empty.into_any_element())
    }
}

/// Where the sidebar's tracked elements were when it last drew.
#[derive(Default)]
pub(super) struct SidebarBounds {
    pub drawing: std::cell::Cell<bool>,
    pub bounds: HashMap<String, Bounds<Pixels>>,
}

impl Workspace {
    fn draw_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let model = self.model();
        let theme = Theme::get(cx).clone();
        // Its elements record where they are again as this draw lays out.
        self.sidebar_bounds.bounds.clear();
        self.status_clock.start_sidebar_frame();
        self.sidebar_bounds.drawing.set(true);
        let content = self.render_sidebar_content(&model, window, &theme, cx);
        self.sidebar_bounds.drawing.set(false);
        // The view lays its contents out on their own, so they fill it as they would
        // filling the sidebar's column.
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(content)
            .into_any_element()
    }
}
