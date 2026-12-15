use super::Workspace;
use crate::{
    rex::host::{Connection, HostCommand},
    ui::{components::small_icon_button, icons::icon, theme::Theme},
};
use gpui::{
    AnyElement, Bounds, Context, Div, ElementId, Pixels, Role, SharedString, Stateful, Toggled,
    anchored, deferred, div, linear_color_stop, linear_gradient, prelude::*, px,
};

const FADE_HEIGHT: gpui::Pixels = px(14.);

/// A list down the sidebar, or across it when the sidebar lies along the top or bottom.
pub(super) fn sidebar_list(horizontal: bool, gap: f32) -> Div {
    let list = div().flex().gap(px(gap));
    if horizontal {
        list.flex_row().items_center()
    } else {
        list.flex_col()
    }
}

impl Workspace {
    /// The sidebar lies along the top or bottom, its contents running across.
    pub(super) fn sidebar_horizontal(&self) -> bool {
        self.settings.interface.sidebar_edge.horizontal()
    }

    /// Sessions only in the sidebar, down a side, with the selected one's tabs across the top
    /// of the panes, as in herdr.
    pub(super) fn tabs_above(&self) -> bool {
        !self.sidebar_horizontal()
            && self.settings.interface.sidebar_tabs == crate::settings::SidebarTabs::Above
    }

    fn sidebar_settings_changed(&self, cx: &mut Context<Self>) {
        self.save_settings();
        cx.notify();
    }

    pub(super) fn show_sidebar_host(&self, id: &str, connection: &Connection) -> bool {
        let sidebar = &self.state.sidebar;
        sidebar.host_selected(id) && (!sidebar.online_only || *connection == Connection::Connected)
    }

    fn toggle_sidebar_host(&mut self, id: &str, cx: &mut Context<Self>) {
        let hosts = self.state.sidebar.selected_hosts.get_or_insert_with(|| {
            self.hosts
                .iter()
                .map(|host| host.config.id.clone())
                .collect()
        });
        if !hosts.remove(id) {
            hosts.insert(id.to_owned());
        }
        self.sidebar_settings_changed(cx);
    }

    pub(super) fn toggle_host_collapsed(&mut self, id: &str, cx: &mut Context<Self>) {
        let collapsed = &mut self.state.sidebar.collapsed_hosts;
        if !collapsed.remove(id) {
            collapsed.insert(id.to_owned());
        }
        self.sidebar_settings_changed(cx);
    }

    pub(super) fn set_session_expanded(
        &mut self,
        host: usize,
        session: String,
        expanded: bool,
        cx: &mut Context<Self>,
    ) {
        let entry = &self.hosts[host];
        let sidebar = &mut self.state.sidebar;
        let host = &entry.config.id;
        let changed = sidebar.session_collapsed(host, &session) == expanded;
        if changed {
            sidebar.set_session_collapsed(host, &session, !expanded);
        }
        if expanded {
            self.loaded_sessions.insert((host.clone(), session.clone()));
            if !entry.handle.snapshot().views.contains_key(&session) {
                entry.handle.send(HostCommand::LoadSession(session));
            }
        }
        if changed {
            self.sidebar_settings_changed(cx);
        } else {
            cx.notify();
        }
    }

    /// Load the tabs of every session the sidebar shows expanded, once per connection, as
    /// Rex does.
    pub(super) fn load_expanded_sessions(&mut self) {
        let mut wanted: Vec<(usize, Option<Vec<String>>)> = Vec::new();
        for (index, host) in self.hosts.iter().enumerate() {
            let id = &host.config.id;
            let model = host.handle.snapshot();
            if model.connection != Connection::Connected {
                wanted.push((index, None));
                continue;
            }
            if !self.show_sidebar_host(id, &model.connection)
                || self.state.sidebar.collapsed_hosts.contains(id)
            {
                continue;
            }
            // Sessions listed alone show what their first tab is in, so all of them load.
            let every = self.tabs_above();
            let sessions = model
                .sessions
                .iter()
                .map(|s| s.session_id.clone())
                .filter(|s| {
                    (every || !self.state.sidebar.session_collapsed(id, s))
                        && !model.views.contains_key(s)
                })
                .collect();
            wanted.push((index, Some(sessions)));
        }
        for (index, sessions) in wanted {
            let host = &self.hosts[index];
            let id = host.config.id.clone();
            let Some(sessions) = sessions else {
                // Views are fetched again after a reconnect.
                self.loaded_sessions.retain(|(h, _)| h != &id);
                continue;
            };
            for session in sessions {
                if self.loaded_sessions.insert((id.clone(), session.clone())) {
                    host.handle.send(HostCommand::LoadSession(session));
                }
            }
        }
    }

    pub(super) fn collapse_other_sessions(
        &mut self,
        session: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        for (index, host) in self.hosts.iter().enumerate() {
            for item in &host.handle.snapshot().sessions {
                if index == self.active && Some(item.session_id.as_str()) == session {
                    continue;
                }
                let sidebar = &mut self.state.sidebar;
                if !sidebar.session_collapsed(&host.config.id, &item.session_id) {
                    sidebar.set_session_collapsed(&host.config.id, &item.session_id, true);
                    changed = true;
                }
            }
        }
        if changed {
            self.sidebar_settings_changed(cx);
        }
    }

    pub(super) fn render_sessions_header(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let sidebar = &self.state.sidebar;
        let label = if sidebar.online_only {
            "Online Hosts".to_owned()
        } else if let Some(selected) = &sidebar.selected_hosts {
            let count = self
                .hosts
                .iter()
                .filter(|host| selected.contains(&host.config.id))
                .count();
            if count == 1 {
                "1 host".into()
            } else {
                format!("{count} hosts")
            }
        } else {
            "Hosts".to_owned()
        };
        // A saved selection that still names every host hides nothing.
        let filtering = sidebar.online_only
            || self
                .hosts
                .iter()
                .any(|host| !sidebar.host_selected(&host.config.id));
        let tint = if filtering {
            theme.primary
        } else {
            theme.text_muted
        };
        let trigger = filter_button("host-filter", theme)
            .role(Role::Button)
            .aria_label(format!("Filter hosts: {label}"))
            .aria_expanded(self.host_filter_open)
            .flex_none()
            .h(px(28.))
            .gap(px(2.))
            .when(self.host_filter_open, |d| d.bg(theme.overlay(0.08)))
            .tooltip(crate::ui::components::tooltip(label, None))
            .child(icon("server").size(px(14.)).text_color(tint))
            .child(
                icon(if self.host_filter_open {
                    "chevron-up"
                } else {
                    "chevron-down"
                })
                .size(px(10.))
                .text_color(tint),
            )
            .child(self.track_bounds("host-filter".into(), cx))
            .on_click(cx.listener(|ws, _, _, cx| {
                ws.host_filter_open = !ws.host_filter_open;
                cx.notify();
            }));
        let heading = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(div().flex_1().min_w_0().child(self.render_filter_field()))
            .when(cfg!(debug_assertions), |d| {
                d.child(
                    div()
                        .px(px(4.))
                        .text_size(px(10.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child("DEV"),
                )
            })
            .child(
                div()
                    .relative()
                    .child(trigger)
                    .when(self.host_filter_open, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top_full()
                                .right_0()
                                .child(self.render_host_filter(theme, cx)),
                        )
                    }),
            );
        div().flex().flex_col().gap(px(6.)).child(heading)
    }

    /// The host filter, as a menu under its button: All Hosts and Online Hosts, then each
    /// host with a checkbox. Clicking a host's name shows only that host.
    fn render_host_filter(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let sidebar = &self.state.sidebar;
        let all_shown = !sidebar.online_only
            && self
                .hosts
                .iter()
                .all(|host| sidebar.host_selected(&host.config.id));
        let check = |shown: bool| {
            icon("check")
                .flex_none()
                .size(px(14.))
                .text_color(theme.text)
                .when(!shown, |d| d.invisible())
        };
        let all = menu_row("all-hosts", theme)
            .role(Role::MenuItemRadio)
            .aria_label("All Hosts")
            .aria_toggled(toggled(all_shown))
            .child(row_icon("stack-2", theme))
            .child(div().flex_1().child("All Hosts"))
            .child(check(all_shown))
            .child(self.track_bounds("host-filter:all".into(), cx))
            .on_click(cx.listener(|ws, _, _, cx| {
                let sidebar = &mut ws.state.sidebar;
                sidebar.selected_hosts = None;
                sidebar.online_only = false;
                ws.sidebar_settings_changed(cx);
            }));
        let online = menu_row("online-hosts", theme)
            .role(Role::MenuItemCheckBox)
            .aria_label("Online Hosts")
            .aria_toggled(toggled(sidebar.online_only))
            .child(row_icon("activity", theme))
            .child(div().flex_1().child("Online Hosts"))
            .child(check(sidebar.online_only))
            .child(self.track_bounds("host-filter:online".into(), cx))
            .on_click(cx.listener(|ws, _, _, cx| {
                ws.state.sidebar.online_only = !ws.state.sidebar.online_only;
                ws.sidebar_settings_changed(cx);
            }));
        let mut menu = div()
            .id("host-filter-menu")
            .occlude()
            .w(px(240.))
            .flex()
            .flex_col()
            .py(px(5.))
            .bg(theme.surface_high)
            .rounded(theme.radius())
            .border(theme.border_width)
            .border_color(if theme.popup_borders {
                theme.border
            } else {
                theme.overlay(0.1)
            })
            .when(theme.popup_shadows, |d| d.shadow_lg())
            .text_size(px(13.))
            .text_color(theme.text)
            .on_mouse_down_out(cx.listener(|ws, event: &gpui::MouseDownEvent, _, cx| {
                // The button toggles the menu itself.
                if ws
                    .element_bounds("host-filter")
                    .is_some_and(|button| button.contains(&event.position))
                {
                    return;
                }
                ws.host_filter_open = false;
                cx.notify();
            }))
            .child(all)
            .child(online)
            .child(
                div()
                    .mx(px(14.))
                    .my(px(5.))
                    .h(px(1.))
                    .bg(theme.overlay(0.1)),
            );
        for host in &self.hosts {
            let id = &host.config.id;
            let label = &host.config.label;
            let selected = sidebar.host_selected(id);
            let connected = host.handle.snapshot().connection == Connection::Connected;
            let solo = div()
                .id(SharedString::from(format!("solo-host-{id}")))
                .relative()
                .flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .gap(px(8.))
                .role(Role::Button)
                .aria_label(format!("Show only {label}"))
                .aria_description(if connected { "Online" } else { "Offline" })
                .child(self.track_bounds(format!("host-filter:solo:{id}"), cx))
                .child(
                    self.host_icon(id, false)
                        .unwrap_or_else(|| row_icon("device-desktop", theme).into_any_element()),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .when(!connected, |d| d.text_color(theme.text_muted))
                        .child(label.clone()),
                )
                .on_click(cx.listener({
                    let id = id.clone();
                    move |ws, _, _, cx| {
                        ws.state.sidebar.selected_hosts = Some([id.clone()].into());
                        ws.sidebar_settings_changed(cx);
                    }
                }));
            let checked = div()
                .id(SharedString::from(format!("check-host-{id}")))
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(22.))
                .cursor_pointer()
                .role(Role::CheckBox)
                .aria_label(label.clone())
                .aria_toggled(toggled(selected))
                .child(self.track_bounds(format!("host-filter:check:{id}"), cx))
                .child(checkbox(selected, theme))
                .on_click(cx.listener({
                    let id = id.clone();
                    move |ws, _, _, cx| ws.toggle_sidebar_host(&id, cx)
                }));
            menu = menu.child(
                menu_row(SharedString::from(format!("host-row-filter-{id}")), theme)
                    .pr(px(4.))
                    .child(solo)
                    .child(checked),
            );
        }
        deferred(
            anchored()
                .anchor(gpui::Anchor::TopRight)
                .snap_to_window_with_margin(px(8.))
                .child(div().pt(px(4.)).child(menu)),
        )
        .with_priority(2)
        .into_any_element()
    }

    /// The buttons along the sidebar's foot, as Rex's: a new session and a new host.
    pub(super) fn render_sidebar_footer(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let button = |id: &'static str, name: &'static str| {
            small_icon_button(id, name, theme.text_muted, theme, |_, _, _| {})
                .size(px(26.))
                .relative()
                .child(self.track_bounds(id.into(), cx))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .gap(px(2.))
            .when(!self.sidebar_horizontal(), |d| d.h(px(36.)))
            .px(px(10.))
            .child(
                button("sidebar-new-session", "copy-plus")
                    .tooltip(self.tip("session.new", None))
                    .on_click(cx.listener(|ws, _, _, cx| ws.new_session(ws.active, cx))),
            )
            .child(
                button("sidebar-add-host", "world-plus")
                    .tooltip(self.tip("client.host.add", None))
                    .on_click(cx.listener(|ws, _, window, cx| ws.open_add_host(window, cx))),
            )
    }

    /// The sidebar's color at its chosen opacity; it lies under the panes too.
    pub(super) fn sidebar_surface(&self, theme: &Theme) -> gpui::Hsla {
        theme
            .sidebar
            .opacity(self.settings.interface.sidebar_opacity())
    }

    pub(super) fn sidebar_scroll(
        &self,
        id: &'static str,
        content: Div,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> AnyElement {
        // The spacers travel with the rows; the fades stay over the viewport edges. A fade
        // only hides rows on an opaque sidebar; on a translucent one it would show as a band.
        // Across the top or bottom, the list scrolls sideways and fades at its ends.
        let horizontal = self.sidebar_horizontal();
        let surface = self.sidebar_surface(theme);
        let opaque = surface.a >= 1.;
        let fade = |start: bool| {
            let angle = match (horizontal, start) {
                (false, true) => 180.,
                (false, false) => 0.,
                (true, true) => 90.,
                (true, false) => 270.,
            };
            div()
                .absolute()
                .map(|d| {
                    if horizontal {
                        d.top_0().bottom_0().w(FADE_HEIGHT)
                    } else {
                        d.left_0().right_0().h(FADE_HEIGHT)
                    }
                })
                .when(start && horizontal, |d| d.left_0())
                .when(!start && horizontal, |d| d.right_0())
                .when(start && !horizontal, |d| d.top_0())
                .when(!start && !horizontal, |d| d.bottom_0())
                .when(opaque, |d| {
                    d.bg(linear_gradient(
                        angle,
                        linear_color_stop(surface, 0.),
                        linear_color_stop(surface.opacity(0.), 1.),
                    ))
                })
        };
        let (start, end) = if horizontal {
            ("sidebar-fade:left", "sidebar-fade:right")
        } else {
            ("sidebar-fade:top", "sidebar-fade:bottom")
        };
        div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .map(|d| if horizontal { d.h_full() } else { d.flex_col() })
            .child(
                content
                    .id(id)
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .map(|list| {
                        if horizontal {
                            list.items_center().px(FADE_HEIGHT).overflow_x_scroll()
                        } else {
                            list.flex_col()
                                .px(px(10.))
                                .py(FADE_HEIGHT)
                                .overflow_y_scroll()
                        }
                    })
                    .when(id == "sidebar-sessions", |list| {
                        list.track_scroll(&self.sessions_scroll)
                    }),
            )
            .child(fade(true).child(self.track_bounds(start.into(), cx)))
            .child(fade(false).child(self.track_bounds(end.into(), cx)))
            .into_any_element()
    }

    /// Reveal the selected row once, without undoing manual scrolling or opening collapsed hosts.
    pub(super) fn reveal_sidebar_session(&mut self, row: Bounds<Pixels>, cx: &mut Context<Self>) {
        let scroll = &self.sessions_scroll;
        let viewport = scroll.bounds();
        let inset = FADE_HEIGHT + px(4.);
        let horizontal = self.sidebar_horizontal();
        let (start, end, row_start, row_end) = if horizontal {
            (viewport.left(), viewport.right(), row.left(), row.right())
        } else {
            (viewport.top(), viewport.bottom(), row.top(), row.bottom())
        };
        let (start, end) = (start + inset, end - inset);
        let delta = if row_start < start {
            start - row_start
        } else if row_end > end {
            end - row_end
        } else {
            return;
        };
        let mut offset = scroll.offset();
        if horizontal {
            offset.x = (offset.x + delta).clamp(-scroll.max_offset().x, px(0.));
        } else {
            offset.y = (offset.y + delta).clamp(-scroll.max_offset().y, px(0.));
        }
        scroll.set_offset(offset);
        cx.notify();
    }
}

fn filter_button(id: impl Into<ElementId>, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id.into())
        .relative()
        .focusable()
        .tab_index(0)
        .flex()
        .items_center()
        .h(px(26.))
        .px(px(6.))
        .rounded(theme.radius_small())
        .border_2()
        .border_color(theme.text.opacity(0.))
        .text_size(px(12.))
        .text_color(theme.text)
        .cursor_pointer()
        .hover(|d| d.bg(theme.overlay(0.08)))
        .focus_visible(|d| d.border_color(theme.primary))
}

fn toggled(checked: bool) -> Toggled {
    if checked {
        Toggled::True
    } else {
        Toggled::False
    }
}

fn checkbox(checked: bool, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(15.))
        .rounded(theme.radius_small().max(px(3.)))
        .border_1()
        .border_color(theme.overlay(0.3))
        .when(checked, |d| {
            d.bg(theme.primary)
                .border_color(theme.primary)
                .child(icon("check").size(px(11.)).text_color(theme.on_primary))
        })
}

/// A row of a sidebar menu, spaced like the context menu's.
fn menu_row(id: impl Into<ElementId>, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id.into())
        .relative()
        .flex()
        .items_center()
        .gap(px(8.))
        .mx(px(5.))
        .px(px(9.))
        .h(px(28.))
        .rounded(theme.radius())
        .cursor_pointer()
        .hover(|d| d.bg(theme.overlay(0.08)))
}

fn row_icon(name: &'static str, theme: &Theme) -> gpui::Svg {
    icon(name)
        .flex_none()
        .size(px(15.))
        .text_color(theme.text_muted)
}
