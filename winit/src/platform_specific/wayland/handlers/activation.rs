use cctk::sctk::{
    activation::{ActivationHandler, RequestData, RequestDataExt},
    delegate_activation,
    reexports::client::protocol::{wl_seat::WlSeat, wl_surface::WlSurface},
};
use iced_futures::futures::channel::oneshot::Sender;

use crate::platform_specific::wayland::event_loop::state::SctkState;

pub struct IcedRequestData {
    id: u32,
    data: RequestData,
    /// WMDE: the window to activate with the token, for a request nobody waits on.
    activate: Option<WlSurface>,
}

impl IcedRequestData {
    pub fn new(data: RequestData, id: u32) -> IcedRequestData {
        IcedRequestData {
            data,
            id,
            activate: None,
        }
    }

    pub fn activating(
        data: RequestData,
        surface: WlSurface,
    ) -> IcedRequestData {
        IcedRequestData {
            data,
            id: 0,
            activate: Some(surface),
        }
    }
}

impl RequestDataExt for IcedRequestData {
    fn app_id(&self) -> Option<&str> {
        self.data.app_id()
    }

    fn seat_and_serial(&self) -> Option<(&WlSeat, u32)> {
        self.data.seat_and_serial()
    }

    fn surface(&self) -> Option<&WlSurface> {
        self.data.surface()
    }
}

impl ActivationHandler for SctkState {
    type RequestData = IcedRequestData;

    fn new_token(&mut self, token: String, data: &Self::RequestData) {
        if let Some(surface) = data.activate.as_ref() {
            if let Some(activation_state) = self.activation_state.as_ref() {
                activation_state.activate::<SctkState>(surface, token);
            }
        } else if let Some(tx) = self.token_senders.remove(&data.id) {
            _ = tx.send(Some(token));
        } else {
            log::error!("Missing activation request Id.");
        }
    }
}

delegate_activation!(SctkState, IcedRequestData);
