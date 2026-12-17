// WMDE: the other program's window a window is a child of, imported through xdg-foreign v2.

use cctk::sctk;
use sctk::reexports::client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::xdg::foreign::zv2::client::zxdg_imported_v2::{
    self, ZxdgImportedV2,
};

use crate::core::window;
use crate::event_loop::state::SctkState;

impl Dispatch<ZxdgImportedV2, window::Id> for SctkState {
    fn event(
        state: &mut Self,
        proxy: &ZxdgImportedV2,
        event: <ZxdgImportedV2 as Proxy>::Event,
        id: &window::Id,
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        // The handle named nothing, or the parent is gone: the compositor has dropped the
        // relationship, and the window goes on without a parent.
        if let zxdg_imported_v2::Event::Destroyed = event {
            log::warn!(
                "the foreign parent of window {id:?} is gone or was never valid"
            );
            if state.xdg_imported.get(id) == Some(proxy) {
                _ = state.xdg_imported.remove(id);
            }
            proxy.destroy();
        }
    }
}
