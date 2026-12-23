pub mod commands;
pub mod conversion;
pub(crate) mod event_loop;
pub(crate) mod handlers;
pub mod keymap;
pub mod sctk_event;
pub mod subsurface_widget;
pub mod winit_window;

use super::{PlatformSpecific, SurfaceIdWrapper};
use crate::{Control, CreateCompositor, Program, WindowManager};

use crate::platform_specific::UserInterfaces;
use cctk::sctk::reexports::calloop;
use cctk::sctk::reexports::client::protocol::wl_surface::WlSurface;
use cctk::sctk::seat::keyboard::Modifiers;
use cursor_icon::CursorIcon;
use iced_futures::futures::channel::mpsc;
use iced_graphics::{Compositor, compositor};
use iced_runtime::core::{Vector, window};
use raw_window_handle::{DisplayHandle, HasDisplayHandle, HasWindowHandle};
use raw_window_handle::{HasRawDisplayHandle, RawWindowHandle};
use sctk_event::{PopupEventVariant, SctkEvent};
use std::sync::OnceLock;
use std::{collections::HashMap, sync::Arc};
use subsurface_widget::{SubsurfaceInstance, SubsurfaceState};
use wayland_backend::client::ObjectId;
use wayland_client::{Connection, Proxy};
use winit::dpi::Size;
use winit::event_loop::OwnedDisplayHandle;
use winit::window::ImePurpose;

pub(crate) enum Action {
    Action(iced_runtime::platform_specific::wayland::Action),
    SetCursor(ObjectId, CursorIcon),
    SetCursorVisible(ObjectId, bool),
    RequestRedraw(ObjectId),
    TrackWindow(Arc<dyn winit::window::Window>, window::Id),
    /// WMDE: makes window `id` a child of `parent`, modal to it when `modal`; `done` is sent
    /// once the requests are out.
    SetParent {
        id: window::Id,
        parent: ParentWindow,
        modal: bool,
        done: std::sync::mpsc::Sender<()>,
    },
    /// WMDE: brings window `id` to the front, with an activation token earned by the last
    /// input this client had.
    FocusWindow(window::Id),
    ResizeWindow(window::Id),
    RemoveWindow(window::Id),
    Dropped(SurfaceIdWrapper),
    SubsurfaceResize(window::Id, Size),
    SetImeAllowed(bool),
    SetImeCursorArea(i32, i32, i32, i32),
    SetImePurpose(ImePurpose),
}

impl std::fmt::Debug for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Action(arg0) => f.debug_tuple("Action").field(arg0).finish(),
            Self::SetCursor(arg0, arg1) => {
                f.debug_tuple("SetCursor").field(arg0).field(arg1).finish()
            }
            Self::SetCursorVisible(arg0, arg1) => f
                .debug_tuple("SetCursorVisible")
                .field(arg0)
                .field(arg1)
                .finish(),
            Self::RequestRedraw(arg0) => {
                f.debug_tuple("RequestRedraw").field(arg0).finish()
            }
            Self::TrackWindow(_arg0, arg1) => {
                f.debug_tuple("TrackWindow").field(arg1).finish()
            }
            Self::SetParent {
                id, parent, modal, ..
            } => f
                .debug_struct("SetParent")
                .field("id", id)
                .field("parent", parent)
                .field("modal", modal)
                .finish(),
            Self::FocusWindow(arg0) => {
                f.debug_tuple("FocusWindow").field(arg0).finish()
            }
            Self::RemoveWindow(arg0) => {
                f.debug_tuple("RemoveWindow").field(arg0).finish()
            }
            Self::Dropped(_surface_id_wrapper) => write!(f, "Dropped"),
            Self::SubsurfaceResize(id, size) => f
                .debug_tuple("SubsurfaceResize")
                .field(id)
                .field(size)
                .finish(),
            Self::ResizeWindow(arg0) => {
                f.debug_tuple("ResizeWindow").field(arg0).finish()
            }
            Self::SetImeAllowed(allowed) => {
                f.debug_tuple("SetImeAllowed").field(allowed).finish()
            }
            Self::SetImeCursorArea(x, y, width, height) => f
                .debug_tuple("SetImeCursorArea")
                .field(x)
                .field(y)
                .field(width)
                .field(height)
                .finish(),
            Self::SetImePurpose(purpose) => {
                f.debug_tuple("SetImePurpose").field(purpose).finish()
            }
        }
    }
}

/// WMDE: the window a window belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ParentWindow {
    /// A window of this program.
    Own(window::Id),
    /// Another program's window, by the handle it exported through xdg-foreign v2.
    Foreign(String),
}

impl ParentWindow {
    /// The parent `settings` ask for, if any; see `parent` and `foreign_parent` there.
    pub(crate) fn from_settings(
        settings: &iced_runtime::core::window::settings::PlatformSpecific,
    ) -> Option<Self> {
        settings.parent.map(Self::Own).or_else(|| {
            settings
                .foreign_parent
                .as_deref()
                .and_then(foreign_handle)
                .map(Self::Foreign)
        })
    }
}

/// The xdg-foreign handle in a portal request's `parent_window`: `wayland:<handle>` or the
/// bare handle. `None` for an X11 window (`x11:<xid>`) or nothing at all.
fn foreign_handle(parent_window: &str) -> Option<String> {
    if parent_window.starts_with("x11:") {
        return None;
    }
    let handle = parent_window
        .strip_prefix("wayland:")
        .unwrap_or(parent_window);
    (!handle.is_empty()).then(|| handle.to_owned())
}

#[derive(Debug, Default)]
pub(crate) struct WaylandSpecific {
    winit_event_sender: Option<mpsc::UnboundedSender<Control>>,
    proxy: Option<winit::event_loop::EventLoopProxy>,
    sender: Option<calloop::channel::Sender<Action>>,
    /// WMDE: stops the sctk thread on drop; see `Drop for WaylandSpecific`.
    sctk_exit: Option<event_loop::SctkExit>,
    display_handle: Option<OwnedDisplayHandle>,
    conn: Option<Connection>,
    modifiers: Modifiers,
    surface_ids: HashMap<ObjectId, SurfaceIdWrapper>,
    subsurface_state: Option<SubsurfaceState>,
    surface_subsurfaces: HashMap<window::Id, Vec<SubsurfaceInstance>>,
    popup_toplevels: HashMap<ObjectId, window::Id>,
}

impl PlatformSpecific {
    pub(crate) fn with_wayland(
        mut self,
        tx: mpsc::UnboundedSender<Control>,
        raw: winit::event_loop::EventLoopProxy,
        display: OwnedDisplayHandle,
    ) -> Self {
        self.wayland.winit_event_sender = Some(tx);
        self.wayland.conn = match display.raw_display_handle() {
            Ok(raw_window_handle::RawDisplayHandle::Wayland(
                wayland_display_handle,
            )) => {
                let backend = unsafe {
                    wayland_backend::client::Backend::from_foreign_display(
                        wayland_display_handle.display.as_ptr().cast(),
                    )
                };
                Some(Connection::from_backend(backend))
            }
            Ok(_) => {
                log::warn!("Non-Wayland display handle");
                None
            }
            Err(_) => {
                log::error!("No display handle");
                None
            }
        };
        self.wayland.display_handle = Some(display);
        self.wayland.proxy = Some(raw);
        self.wayland.spawn_sctk();
        self
    }

    /// WMDE: makes window `id` a child of `parent`, modal to it when `modal`.
    ///
    /// The sctk thread sends the requests, and this waits until it has: a compositor places a
    /// window by its parent when the window maps, so they have to be out before the window's
    /// first commit, which this thread makes. The wait is bounded, so a busy sctk thread
    /// costs the placement, never the window.
    pub(crate) fn set_parent(
        &mut self,
        id: window::Id,
        parent: ParentWindow,
        modal: bool,
    ) {
        let (done, sent) = std::sync::mpsc::channel();
        self.send_wayland(Action::SetParent {
            id,
            parent,
            modal,
            done,
        });
        // An action that found no sctk thread drops `done`, which ends the wait at once.
        if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
            sent.recv_timeout(std::time::Duration::from_millis(100))
        {
            log::warn!(
                "parent of window {id:?} not set before its first frame"
            );
        }
    }

    pub(crate) fn send_wayland(&mut self, action: Action) {
        if self.wayland.sender.is_none()
            && self.wayland.winit_event_sender.is_some()
            && self.wayland.display_handle.is_some()
            && self.wayland.proxy.is_some()
        {
            self.wayland.spawn_sctk();
        }

        if let Some(tx) = self.wayland.sender.as_ref() {
            _ = tx.send(action);
        } else {
            log::info!("Did not process wayland Action.");
        }
    }
}

impl WaylandSpecific {
    fn spawn_sctk(&mut self) {
        match crate::platform_specific::event_loop::SctkEventLoop::new(
            self.winit_event_sender.clone().unwrap(),
            self.proxy.clone().unwrap(),
            self.display_handle.clone().unwrap(),
        ) {
            Ok((sender, exit)) => {
                self.sender = Some(sender);
                self.sctk_exit = Some(exit);
            }
            Err(_) => self.sender = None,
        }
    }

    pub(crate) fn conn(&self) -> Option<&Connection> {
        self.conn.as_ref()
    }

    /// Whether a popup opened from `toplevel` is alive.
    pub(crate) fn has_popup(&self, toplevel: window::Id) -> bool {
        self.popup_toplevels.values().any(|id| *id == toplevel)
    }

    pub(crate) async fn handle_event<'a, 'b, P>(
        &mut self,
        e: SctkEvent,
        events: &mut Vec<(Option<window::Id>, iced_runtime::core::Event)>,
        program: &'a crate::program::Instance<P>,
        compositor: &mut Option<
            <<P as Program>::Renderer as compositor::Default>::Compositor,
        >,
        window_manager: &mut WindowManager<
            P,
            <<P as Program>::Renderer as compositor::Default>::Compositor,
        >,
        user_interfaces: &mut UserInterfaces<'a, P>,
        clipboard: &mut crate::Clipboard,
        create_compositor: CreateCompositor<'b, P>,
    ) where
        P: Program,
    {
        let Self {
            winit_event_sender,
            proxy,
            sender,
            sctk_exit: _,
            display_handle,
            conn,
            surface_ids,
            modifiers,
            subsurface_state,
            surface_subsurfaces,
            popup_toplevels,
        } = self;

        if let SctkEvent::PopupEvent {
            variant,
            parent_id,
            parent_window,
            id,
            ..
        } = &e
        {
            match variant {
                PopupEventVariant::Created(..) => {
                    // A nested popup's parent is itself a popup so inhreit its toplevel
                    let toplevel = popup_toplevels
                        .get(&parent_id.id())
                        .copied()
                        .unwrap_or(*parent_window);
                    _ = popup_toplevels.insert(id.id(), toplevel);
                }
                PopupEventVariant::Done => {
                    _ = popup_toplevels.remove(&id.id());
                }
                _ => {}
            }
        }

        match e {
            sctk_event => {
                let Some(sender) = sender.as_ref() else {
                    log::warn!("Missing calloop sender");
                    return Default::default();
                };
                let Some(event_sender) = winit_event_sender.as_mut() else {
                    log::warn!("Missing control sender");
                    return Default::default();
                };
                let Some(proxy) = proxy.as_ref() else {
                    log::warn!("Missing event loop proxy");
                    return Default::default();
                };

                sctk_event
                    .process(
                        modifiers,
                        program,
                        compositor,
                        window_manager,
                        surface_ids,
                        sender,
                        event_sender,
                        proxy,
                        user_interfaces,
                        events,
                        clipboard,
                        subsurface_state,
                        create_compositor,
                    )
                    .await;
            }
        };
    }

    pub(crate) fn retain_subsurfaces<F: Fn(window::Id) -> bool>(
        &mut self,
        keep: F,
    ) {
        self.surface_subsurfaces.retain(|k, v| keep(*k))
    }

    pub(crate) fn clear_subsurface_list(&mut self) {
        let _ = crate::subsurface_widget::take_subsurfaces();
    }

    pub(crate) fn update_subsurfaces(
        &mut self,
        id: window::Id,
        wl_surface: &WlSurface,
    ) {
        let subsurfaces = crate::subsurface_widget::take_subsurfaces();
        let mut entry = self.surface_subsurfaces.entry(id);
        let surface_subsurfaces = entry.or_default();
        let Some(subsurface_state) = self.subsurface_state.as_mut() else {
            return;
        };

        subsurface_state.update_subsurfaces(
            wl_surface,
            surface_subsurfaces,
            &subsurfaces,
        );
    }

    pub(crate) fn create_surface(
        &mut self,
    ) -> Option<Box<dyn HasWindowHandle + Send + Sync + 'static>> {
        if let Some(subsurface_state) = self.subsurface_state.as_mut() {
            let wl_surface = subsurface_state.create_surface();
            Some(Box::new(Window(wl_surface)))
        } else {
            None
        }
    }

    pub(crate) fn update_surface_shm(
        &mut self,
        window: &dyn HasWindowHandle,
        width: u32,
        height: u32,
        scale: f64,
        data: &[u8],
        offset: Vector,
    ) {
        if let Some(subsurface_state) = self.subsurface_state.as_mut() {
            if let RawWindowHandle::Wayland(window) =
                window.window_handle().unwrap().as_raw()
            {
                let id = unsafe {
                    ObjectId::from_ptr(
                        WlSurface::interface(),
                        window.surface.as_ptr().cast(),
                    )
                    .unwrap()
                };
                let surface =
                    WlSurface::from_id(self.conn.as_ref().unwrap(), id)
                        .unwrap();
                subsurface_state.update_surface_shm(
                    &surface, width, height, scale, data, offset,
                );
            }
        }
    }
}

struct Window(WlSurface);

impl HasWindowHandle for Window {
    fn window_handle(
        &self,
    ) -> Result<
        raw_window_handle::WindowHandle<'_>,
        raw_window_handle::HandleError,
    > {
        Ok(unsafe {
            raw_window_handle::WindowHandle::borrow_raw(
                raw_window_handle::RawWindowHandle::Wayland(
                    raw_window_handle::WaylandWindowHandle::new(
                        std::ptr::NonNull::new(self.0.id().as_ptr() as *mut _)
                            .unwrap(),
                    ),
                ),
            )
        })
    }
}

/// WMDE: the sctk thread works on winit's `wl_display` through a foreign backend, so its
/// protocol objects have to be destroyed before winit disconnects the display: a thread still
/// destroying them then crashes inside libwayland. The display stays connected while
/// `display_handle` lives, and fields are dropped after this body, so the thread is stopped and
/// waited for here. The wait is bounded: a stuck thread delays the exit, never blocks it.
impl Drop for WaylandSpecific {
    fn drop(&mut self) {
        let Some(exit) = self.sctk_exit.take() else {
            return;
        };
        exit.stop.store(true, std::sync::atomic::Ordering::Release);
        // The only action sender: dropping it wakes the thread's event loop.
        drop(self.sender.take());
        if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
            exit.exited.recv_timeout(std::time::Duration::from_secs(1))
        {
            log::warn!(
                "SCTK thread did not stop before the display was released"
            );
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::foreign_handle;

    #[test]
    fn a_portal_parent_window_gives_its_handle() {
        assert_eq!(
            foreign_handle("wayland:2c5a4e1f").as_deref(),
            Some("2c5a4e1f")
        );
        assert_eq!(foreign_handle("2c5a4e1f").as_deref(), Some("2c5a4e1f"));
    }

    #[test]
    fn no_handle_from_an_x11_window_or_nothing() {
        assert_eq!(foreign_handle("x11:3a00004"), None);
        assert_eq!(foreign_handle("wayland:"), None);
        assert_eq!(foreign_handle(""), None);
    }
}
