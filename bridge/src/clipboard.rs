//! Forward only text selections over SBX's native Wayland data device.
//! The SBX compositor controls when a paste is offered. No clipboard polling.
use super::*;
use smithay::wayland::selection::{
    data_device::{
        clear_data_device_selection, current_data_device_selection_userdata,
        request_data_device_client_selection, set_data_device_selection,
    },
    SelectionSource, SelectionTarget,
};
use wayland_client::protocol::{
    wl_data_device as device, wl_data_device_manager as manager, wl_data_offer as offer,
    wl_data_source as source,
};

pub(super) struct Clipboard {
    manager: manager::WlDataDeviceManager,
    device: device::WlDataDevice,
    queue: QueueHandle<App>,
    pending: Vec<(offer::WlDataOffer, Vec<String>)>,
    incoming: Option<(offer::WlDataOffer, Vec<String>)>,
    outgoing: Option<source::WlDataSource>,
    focused: bool,
    serial: Option<(u32, Instant)>,
}

fn text(mime: &str) -> bool {
    matches!(
        mime,
        "text/plain" | "text/plain;charset=utf-8" | "text/plain;charset=UTF-8" | "UTF8_STRING"
    )
}

impl Clipboard {
    pub(super) fn bind(
        globals: &wayland_client::globals::GlobalList,
        seat: &seat::WlSeat,
        q: &QueueHandle<App>,
    ) -> Option<Self> {
        let manager: manager::WlDataDeviceManager = globals.bind(q, 1..=3, ()).ok()?;
        let device = manager.get_data_device(seat, q, ());
        Some(Self {
            manager,
            device,
            queue: q.clone(),
            pending: vec![],
            incoming: None,
            outgoing: None,
            focused: false,
            serial: None,
        })
    }

    fn discard(&mut self) {
        if let Some((offer, _)) = self.incoming.take() {
            offer.destroy();
        }
    }

    fn take_offer(&mut self, id: &offer::WlDataOffer) -> Option<(offer::WlDataOffer, Vec<String>)> {
        let index = self.pending.iter().position(|(o, _)| o == id)?;
        Some(self.pending.swap_remove(index))
    }
}

impl App {
    fn clipboard(&mut self) -> Option<&mut Clipboard> {
        self.host.as_mut()?.clipboard.as_mut()
    }

    pub(super) fn clipboard_input(&mut self, serial: u32) {
        if let Some(c) = self.clipboard().filter(|c| c.focused) {
            c.serial = Some((serial, Instant::now()));
        }
    }

    pub(super) fn clipboard_focus(&mut self, focused: bool) {
        if let Some(c) = self.clipboard() {
            c.focused = focused;
            if !focused {
                c.serial = None;
                c.discard();
            }
            self.publish_offer();
        }
    }

    fn publish_offer(&self) {
        let incoming = self
            .host
            .as_ref()
            .and_then(|h| h.clipboard.as_ref())
            .filter(|c| c.focused)
            .and_then(|c| c.incoming.as_ref());
        if let Some((offer, types)) = incoming {
            set_data_device_selection(&self.dh, &self.seat, types.clone(), offer.clone());
        } else if current_data_device_selection_userdata(&self.seat).is_some() {
            clear_data_device_selection(&self.dh, &self.seat);
        }
    }
}

impl SelectionHandler for App {
    type SelectionUserData = offer::WlDataOffer;

    fn new_selection(
        &mut self,
        ty: SelectionTarget,
        source: Option<SelectionSource>,
        _: Seat<Self>,
    ) {
        if ty != SelectionTarget::Clipboard {
            return;
        }
        let Some(c) = self.clipboard() else { return };
        c.discard();
        if let Some(old) = c.outgoing.take() {
            old.destroy();
        }
        let Some(source) = source else { return };
        let Some((serial, when)) = c.serial.take() else {
            return;
        };
        if when.elapsed() > Duration::from_secs(5) {
            return;
        }
        let types: Vec<_> = source
            .mime_types()
            .into_iter()
            .filter(|m| text(m))
            .collect();
        if types.is_empty() {
            return;
        }
        let outgoing = c.manager.create_data_source(&c.queue, ());
        for mime in types {
            outgoing.offer(mime);
        }
        c.device.set_selection(Some(&outgoing), serial);
        c.outgoing = Some(outgoing);
    }

    fn send_selection(
        &mut self,
        ty: SelectionTarget,
        mime: String,
        fd: OwnedFd,
        _: Seat<Self>,
        offer: &offer::WlDataOffer,
    ) {
        let Some(c) = self.clipboard().filter(|c| c.focused) else {
            return;
        };
        if ty == SelectionTarget::Clipboard
            && c.incoming
                .as_ref()
                .is_some_and(|(o, t)| o == offer && t.contains(&mime))
        {
            offer.receive(mime, fd.as_fd());
        }
    }
}

delegate_noop!(App: ignore manager::WlDataDeviceManager);
impl Dispatch<device::WlDataDevice, ()> for App {
    wayland_client::event_created_child!(App,device::WlDataDevice,[
        device::EVT_DATA_OFFER_OPCODE => (offer::WlDataOffer, ())
    ]);
    fn event(
        a: &mut Self,
        _: &device::WlDataDevice,
        e: device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(c) = a.clipboard() else { return };
        match e {
            device::Event::DataOffer { id } => c.pending.push((id, vec![])),
            device::Event::Enter { id: Some(id), .. } => {
                c.take_offer(&id);
                id.destroy();
            }
            device::Event::Selection { id } => {
                c.discard();
                if let Some(offer) = id.and_then(|id| c.take_offer(&id)) {
                    // While we own the host selection a compositor can offer it back
                    // to us. Importing it would cancel Chromium's original source.
                    if c.outgoing.is_some() || offer.1.is_empty() {
                        offer.0.destroy();
                    } else {
                        c.incoming = Some(offer);
                    }
                }
                a.publish_offer();
            }
            _ => {}
        }
    }
}

handler!(offer::WlDataOffer, offer::Event, |a, o, e, _q| {
    if let offer::Event::Offer { mime_type } = e {
        if let Some((_, types)) = a
            .clipboard()
            .and_then(|c| c.pending.iter_mut().find(|(id, _)| id == o))
        {
            if text(&mime_type) && !types.contains(&mime_type) {
                types.push(mime_type);
            }
        }
    }
});
handler!(source::WlDataSource, source::Event, |a, o, e, _q| {
    let Some(c) = a.clipboard().filter(|c| c.outgoing.as_ref() == Some(o)) else {
        return;
    };
    match e {
        source::Event::Cancelled => {
            c.outgoing = None;
            o.destroy();
        }
        source::Event::Send { mime_type, fd } if text(&mime_type) => {
            let _ = request_data_device_client_selection(&a.seat, mime_type, fd);
        }
        _ => {}
    }
});

#[test]
fn text_only() {
    assert!(text("text/plain;charset=utf-8"));
    for m in [
        "text/html",
        "image/png",
        "text/uri-list",
        "application/octet-stream",
    ] {
        assert!(!text(m));
    }
}
