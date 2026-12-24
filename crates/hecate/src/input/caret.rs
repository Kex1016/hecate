//! Where the text cursor is, for a zoomed screen to follow what is typed.
//!
//! An app tells its input method (text-input-v3), and smithay keeps that to itself unless an input
//! method has a popup up. Every request of every client passes through the `Dispatch` below, which
//! is what smithay's `delegate_dispatch2!` writes, plus a look at the text inputs'.

use std::any::Any;
use std::collections::HashMap;

use smithay::reexports::wayland_protocols::wp::text_input::zv3::server::zwp_text_input_v3::{
    self, ZwpTextInputV3,
};
use smithay::reexports::wayland_server::backend::{ClientId, ObjectId};
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};
use smithay::utils::{Logical, Rectangle};
use smithay::wayland::{Dispatch2, GlobalDispatch2};

use crate::state::State;

/// The rectangles apps have named but not committed yet.
#[derive(Debug, Default)]
pub struct Carets(HashMap<ObjectId, Rectangle<i32, Logical>>);

impl State {
    fn note_caret(&mut self, text_input: &ZwpTextInputV3, request: &zwp_text_input_v3::Request) {
        if !self.hecate.zoom.follows_typing() {
            return;
        }
        match request {
            zwp_text_input_v3::Request::SetCursorRectangle { x, y, width, height } => {
                let rect = Rectangle::new((*x, *y).into(), (*width, *height).into());
                self.hecate.carets.0.insert(text_input.id(), rect);
            }
            zwp_text_input_v3::Request::Commit => {
                let Some(rect) = self.hecate.carets.0.remove(&text_input.id()) else {
                    return;
                };
                let focus = self.keyboard_focus();
                if let Some(surface) = focus.filter(|s| s.id().same_client_as(&text_input.id())) {
                    self.hecate.zoom.caret = Some((surface, rect));
                }
            }
            _ => {}
        }
    }
}

impl<I, UserData> Dispatch<I, UserData> for State
where
    I: Resource + 'static,
    I::Request: 'static,
    UserData: Dispatch2<I, State>,
{
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &I,
        request: I::Request,
        data: &UserData,
        dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let Some(text_input) = (resource as &dyn Any).downcast_ref::<ZwpTextInputV3>()
            && let Some(request) = (&request as &dyn Any).downcast_ref()
        {
            state.note_caret(text_input, request);
        }
        data.request(state, client, resource, request, dhandle, data_init);
    }

    fn destroyed(state: &mut Self, client: ClientId, resource: &I, data: &UserData) {
        if !state.hecate.carets.0.is_empty() {
            state.hecate.carets.0.remove(&resource.id());
        }
        data.destroyed(state, client, resource);
    }
}

impl<I, UserData> GlobalDispatch<I, UserData> for State
where
    I: Resource + 'static,
    UserData: GlobalDispatch2<I, State>,
{
    fn bind(
        state: &mut Self,
        dhandle: &DisplayHandle,
        client: &Client,
        resource: New<I>,
        data: &UserData,
        data_init: &mut DataInit<'_, Self>,
    ) {
        data.bind(state, dhandle, client, resource, data_init);
    }

    fn can_view(client: Client, data: &UserData) -> bool {
        data.can_view(&client)
    }
}
