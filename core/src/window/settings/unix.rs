//! Platform specific settings for Unix.

/// The platform specific window settings of an application.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlatformSpecific {
    /// Sets the application id of the window.
    ///
    /// As a best practice, it is suggested to select an application id that match
    /// the basename of the application’s .desktop file.
    pub application_id: String,

    /// Whether bypass the window manager mapping for x11 windows
    ///
    /// This flag is particularly useful for creating UI elements that need precise
    /// positioning and immediate display without window manager interference.
    pub override_redirect: bool,

    /// WMDE: the window this one belongs to, set as its `xdg_toplevel` parent on Wayland
    /// before the window maps. The parent must be open.
    pub parent: Option<crate::window::Id>,

    /// WMDE: the window this one belongs to when it is another program's: the handle that
    /// program exported through xdg-foreign v2, as a portal request's `parent_window`
    /// carries it (`wayland:<handle>`, or the bare handle). Set before the window maps, like
    /// [`Self::parent`], which wins when both are given. An `x11:` window is ignored.
    pub foreign_parent: Option<String>,

    /// WMDE: hints, through xdg-dialog-v1, that the window is modal to its parent
    /// ([`Self::parent`] or [`Self::foreign_parent`]). A compositor may then centre it on
    /// the parent and keep the parent from taking focus.
    pub modal: bool,
}
