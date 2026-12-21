// Adapted from Smithay 0.7 examples/minimal.rs (see SMITHAY-LICENSE.txt).
use std::{os::unix::io::OwnedFd, sync::Arc};

use smithay::{
    backend::renderer::{
        element::{
            surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
            Kind,
        },
        utils::{draw_render_elements, on_commit_buffer_handler},
        Color32F, Frame, Renderer,
    },
    delegate_compositor, delegate_data_device, delegate_seat, delegate_shm, delegate_xdg_shell,
    input::{keyboard::FilterResult, Seat, SeatHandler, SeatState},
    reexports::wayland_server::{protocol::wl_seat, Display},
    utils::{Rectangle, Serial, Transform},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            with_surface_tree_downward, CompositorClientState, CompositorHandler, CompositorState,
            SurfaceAttributes, TraversalAction,
        },
        selection::{
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
            },
            SelectionHandler,
        },
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
        },
        shm::{ShmHandler, ShmState},
    },
};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1 as fsm, wp_fractional_scale_v1 as fs,
};
use wayland_protocols::xdg::shell::server::xdg_toplevel;
use wayland_server::{
    backend::{ClientData, ClientId, DisconnectReason},
    protocol::{
        wl_buffer,
        wl_surface::{self, WlSurface},
    },
    Client, ListeningSocket,
};

impl BufferHandler for App {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl XdgShellHandler for App {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        surface.with_pending_state(|state| {
            state.size = Some(self.size.into());
            state.states.set(xdg_toplevel::State::Maximized);
            state.states.set(xdg_toplevel::State::Activated);
        });
        surface.send_configure();
    }

    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        self.place_popup(&surface, positioner);
        let _ = self.popups.track_popup(PopupKind::Xdg(surface.clone()));
        let _ = surface.send_configure();
    }

    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let popup = PopupKind::Xdg(surface.clone());
        let Ok(root) = find_popup_root_surface(&popup) else {
            return;
        };
        if self.front.as_ref() != Some(&root)
            || Seat::<Self>::from_resource(&seat).as_ref() != Some(&self.seat)
        {
            surface.send_popup_done();
            return;
        }
        if let Ok(grab) = self
            .popups
            .grab_popup::<Self>(root, popup, &self.seat, serial)
        {
            let keyboard = self.seat.get_keyboard().unwrap();
            keyboard.set_focus(self, grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
            self.seat.get_pointer().unwrap().set_grab(
                self,
                PopupPointerGrab::new(&grab),
                serial,
                Focus::Keep,
            );
            self.popup_grab = Some(grab);
        }
    }

    fn popup_destroyed(&mut self, _: PopupSurface) {
        self.dirty = true;
    }

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        self.place_popup(&surface, positioner);
        surface.send_repositioned(token);
    }
}

impl DataDeviceHandler for App {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for App {}
impl ServerDndGrabHandler for App {
    fn send(&mut self, _mime_type: String, _fd: OwnedFd, _seat: Seat<Self>) {}
}

impl CompositorHandler for App {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        self.popups.commit(surface);
        self.dirty = true;
        self.frames += 1;
    }
}

impl ShmHandler for App {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl SeatHandler for App {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        use wayland_server::Resource;
        smithay::wayland::selection::data_device::set_data_device_focus(
            &self.dh,
            seat,
            focused.and_then(|s| s.client()),
        );
    }
    fn cursor_image(
        &mut self,
        _seat: &Seat<Self>,
        _image: smithay::input::pointer::CursorImageStatus,
    ) {
    }
}

struct App {
    dh: wayland_server::DisplayHandle,
    compositor_state: CompositorState,
    xdg_shell_state: XdgShellState,
    popups: PopupManager,
    popup_grab: Option<smithay::desktop::PopupGrab<Self>>,
    shm_state: ShmState,
    seat_state: SeatState<Self>,
    data_device_state: DataDeviceState,

    seat: Seat<Self>,
    host: Option<Host>,
    keyboard_active: bool,
    front: Option<WlSurface>,
    scale: i32,
    dirty: bool,
    size: (i32, i32),
    frames: u64,
    pos: (f64, f64),
}

pub fn send_frames_surface_tree(surface: &wl_surface::WlSurface, time: u32) {
    with_surface_tree_downward(
        surface,
        (),
        |_, _, &()| TraversalAction::DoChildren(()),
        |_surf, states, &()| {
            // the surface may not have any user_data if it is a subsurface and has not
            // yet been commited
            for callback in states
                .cached_state
                .get::<SurfaceAttributes>()
                .current()
                .frame_callbacks
                .drain(..)
            {
                callback.done(time);
            }
        },
        |_, _, &()| true,
    );
}

#[derive(Default)]
struct ClientState {
    compositor_state: CompositorClientState,
}
impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {
        println!("initialized");
    }

    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {
        println!("disconnected");
    }
}

// Macros used to delegate protocol handling to types in the app state.
delegate_xdg_shell!(App);
delegate_compositor!(App);
delegate_shm!(App);
delegate_seat!(App);
delegate_data_device!(App);
use smithay::{
    backend::{
        allocator::Fourcc,
        input::{Axis, AxisSource, ButtonState, KeyState},
        renderer::{pixman::PixmanRenderer, Bind, Offscreen},
    },
    desktop::{
        find_popup_root_surface, get_popup_toplevel_coords, utils::under_from_surface_tree,
        PopupKeyboardGrab, PopupKind, PopupManager, PopupPointerGrab, WindowSurfaceType,
    },
    input::pointer::{AxisFrame, ButtonEvent, Focus, MotionEvent},
    output::{Mode, Output, PhysicalProperties, Subpixel},
    utils::SERIAL_COUNTER as SERIAL,
    utils::{Logical, Point},
    wayland::shell::xdg::SurfaceCachedState,
    wayland::{compositor::with_states, output::OutputHandler, shell::xdg::XdgToplevelSurfaceData},
};
use std::{
    io::{Read, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::net::{UnixListener, UnixStream},
    },
    time::{Duration, Instant},
};
use wayland_client::{
    delegate_noop,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{
        wl_buffer as wb, wl_compositor, wl_keyboard as kb, wl_pointer as ptr, wl_registry,
        wl_seat as seat, wl_shm, wl_shm_pool, wl_surface as ws,
    },
    Connection, Dispatch, Proxy, QueueHandle,
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface as xs, xdg_toplevel as xt, xdg_wm_base as wm,
};

impl OutputHandler for App {}
smithay::delegate_output!(App);
struct Host {
    clipboard: Option<clipboard::Clipboard>,
    preferred: Option<u32>,
    _fractional: Option<fs::WpFractionalScaleV1>,
    _conn: Connection,
    surface: ws::WlSurface,
    top: xt::XdgToplevel,
    shm: wl_shm::WlShm,
    _role: xs::XdgSurface,
    _shell: wm::XdgWmBase,
    _seat: seat::WlSeat,
    keyboard: Option<kb::WlKeyboard>,
    pointer: Option<ptr::WlPointer>,
    configured: bool,
    close: bool,
    busy: usize,
    sent: u64,
}
type ResultAny<T> = Result<T, Box<dyn std::error::Error>>;
impl Host {
    fn open() -> ResultAny<(Self, wayland_client::EventQueue<App>)> {
        let path = std::env::var("BRIDGE_DISPLAY").unwrap_or("/run/display/wayland-0".into());
        let conn = Connection::from_socket(UnixStream::connect(path)?)?;
        let (globals, q) = registry_queue_init::<App>(&conn)?;
        let h = &q.handle();
        let comp: wl_compositor::WlCompositor = globals.bind(h, 1..=4, ())?;
        let shm = globals.bind(h, 1..=1, ())?;
        let shell: wm::XdgWmBase = globals.bind(h, 1..=3, ())?;
        let seat = globals.bind(h, 1..=5, ())?;
        let surface = comp.create_surface(h, ());
        let fractional = if surface.version() >= 3 {
            globals
                .bind::<fsm::WpFractionalScaleManagerV1, _, _>(h, 1..=1, ())
                .ok()
                .map(|manager| {
                    let scale = manager.get_fractional_scale(&surface, h, ());
                    manager.destroy();
                    scale
                })
        } else {
            None
        };
        let role = shell.get_xdg_surface(&surface, h, ());
        let top = role.get_toplevel(h, ());
        top.set_app_id("chromium-browser".into());
        top.set_title("Chromium".into());
        surface.commit();
        conn.flush()?;
        Ok((
            Host {
                preferred: fractional.is_none().then_some(120),
                _fractional: fractional,
                _conn: conn,
                surface,
                top,
                shm,
                _role: role,
                _shell: shell,
                clipboard: clipboard::Clipboard::bind(&globals, &seat, h),
                _seat: seat,
                keyboard: None,
                pointer: None,
                configured: false,
                close: false,
                busy: 0,
                sent: 0,
            },
            q,
        ))
    }
}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for App {
    fn event(
        _: &mut App,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
    }
}
delegate_noop!(App: ignore wl_compositor::WlCompositor);
delegate_noop!(App: ignore wl_shm::WlShm);
delegate_noop!(App: ignore wl_shm_pool::WlShmPool);
delegate_noop!(App: ignore ws::WlSurface);
macro_rules! handler { ($obj:ty,$evt:ty,|$a:ident,$o:ident,$e:ident,$q:ident| $body:block) => {
 impl Dispatch<$obj,()> for App {
 fn event($a:&mut App,$o:&$obj,$e:$evt,_:&(),_:&Connection,$q:&QueueHandle<App>) $body
 }
}; }
mod clipboard;
delegate_noop!(App: ignore fsm::WpFractionalScaleManagerV1);
handler!(fs::WpFractionalScaleV1, fs::Event, |a, _o, e, _q| {
    if let fs::Event::PreferredScale { scale } = e {
        a.host.as_mut().unwrap().preferred = Some(scale);
    }
});

// Wayland sends units of 1/120. Round up for integer buffer scales,
// keeping the same pixel budget as the largest supported 1x window.
fn buffer_scale(preferred: u32, (w, h): (i32, i32)) -> i32 {
    if preferred > 120 && i64::from(w) * i64::from(h) <= 2048 * 1536 {
        2
    } else {
        1
    }
}

#[test]
fn scale_respects_pixel_budget() {
    assert_eq!(buffer_scale(120, (1280, 896)), 1);
    assert_eq!(buffer_scale(180, (1280, 896)), 2);
    assert_eq!(buffer_scale(240, (2048, 1536)), 2);
    assert_eq!(buffer_scale(360, (4096, 3072)), 1);
}

handler!(wm::XdgWmBase, wm::Event, |_a, o, e, _q| {
    if let wm::Event::Ping { serial } = e {
        o.pong(serial)
    }
});
handler!(xs::XdgSurface, xs::Event, |a, o, e, _q| {
    if let xs::Event::Configure { serial } = e {
        o.ack_configure(serial);
        a.host.as_mut().unwrap().configured = true;
        a.dirty = true;
        eprintln!("host configure ack {serial}");
    }
});
handler!(xt::XdgToplevel, xt::Event, |a, _o, e, _q| {
    match e {
        xt::Event::Close => a.host.as_mut().unwrap().close = true,
        xt::Event::Configure { width, height, .. } if width > 0 && height > 0 => {
            a.size = (width.clamp(320, 4096), height.clamp(200, 3072));
            for top in a.xdg_shell_state.toplevel_surfaces() {
                top.with_pending_state(|s| s.size = Some(a.size.into()));
                top.send_pending_configure();
            }
        }
        _ => {}
    }
});
handler!(wb::WlBuffer, wb::Event, |a, o, _e, _q| {
    o.destroy();
    a.host.as_mut().unwrap().busy -= 1;
});
// Capabilities describe the entire seat, including devices already bound.
fn sync_device<T>(
    slot: &mut Option<T>,
    present: bool,
    bind: impl FnOnce() -> T,
    release: impl FnOnce(T),
) {
    if present {
        slot.get_or_insert_with(bind);
    } else if let Some(device) = slot.take() {
        release(device);
    }
}
handler!(seat::WlSeat, seat::Event, |a, o, e, q| {
    if let seat::Event::Capabilities { capabilities } = e {
        if let Ok(c) = capabilities.into_result() {
            let host = a.host.as_mut().unwrap();
            let keyboard = c.contains(seat::Capability::Keyboard);
            sync_device(
                &mut host.keyboard,
                keyboard,
                || o.get_keyboard(q, ()),
                |k| {
                    if k.version() >= 3 {
                        k.release()
                    }
                },
            );
            sync_device(
                &mut host.pointer,
                c.contains(seat::Capability::Pointer),
                || o.get_pointer(q, ()),
                |p| {
                    if p.version() >= 3 {
                        p.release()
                    }
                },
            );
            if !keyboard {
                a.focus(false);
            }
        }
    }
});
fn geometry_origin(root: &WlSurface) -> Point<i32, Logical> {
    with_states(root, |s| {
        s.cached_state
            .get::<SurfaceCachedState>()
            .current()
            .geometry
            .unwrap_or_default()
            .loc
    })
}

// XDG popup positions are relative to window geometry, which excludes shadows.
// Use one front-to-back stack for both painting and pointer focus.
fn layers(root: &WlSurface) -> impl Iterator<Item = (WlSurface, Point<i32, Logical>)> {
    let origin = geometry_origin(root);
    PopupManager::popups_for_surface(root)
        .map(move |(popup, loc)| {
            (
                popup.wl_surface().clone(),
                origin + loc - popup.geometry().loc,
            )
        })
        .chain(std::iter::once((root.clone(), (0, 0).into())))
}

impl App {
    fn place_popup(&self, surface: &PopupSurface, positioner: PositionerState) {
        let popup = PopupKind::Xdg(surface.clone());
        let Ok(root) = find_popup_root_surface(&popup) else {
            return;
        };
        let parent = geometry_origin(&root) + get_popup_toplevel_coords(&popup);
        let bounds = Rectangle::new((-parent.x, -parent.y).into(), self.size.into());
        let mut geo = positioner.get_unconstrained_geometry(bounds);
        // The entire guest desktop is one host surface. Even if the client
        // requests no adjustments, never strand a menu outside that surface.
        let left = bounds.loc.x;
        let right = left + bounds.size.w;
        let top = bounds.loc.y;
        let bottom = top + bounds.size.h;
        if let Some(menu) = surface.get_parent_surface().filter(|p| p != &root) {
            // Sliding a submenu on top of its parent can obscure the row
            // that keeps it open. Prefer the other side if it fits.
            let width = with_states(&menu, |s| {
                s.cached_state
                    .get::<SurfaceCachedState>()
                    .current()
                    .geometry
                    .map(|r| r.size.w)
            });
            let requested = positioner.get_geometry();
            if requested.loc.x > right - requested.size.w && -geo.size.w >= left {
                geo.loc.x = -geo.size.w;
            } else if requested.loc.x < left {
                if let Some(w) = width.filter(|w| *w <= right - geo.size.w) {
                    geo.loc.x = w;
                }
            }
        }
        geo.loc.x = geo.loc.x.min(right - geo.size.w).max(left);
        geo.loc.y = geo.loc.y.min(bottom - geo.size.h).max(top);
        surface.with_pending_state(|state| {
            state.positioner = positioner;
            state.geometry = geo;
        });
    }
    // SBX sees a single window. An OAuth window is a new guest toplevel
    // without an outer keyboard leave/enter or even a pointer motion.
    fn sync_front(&mut self) {
        let next = self
            .xdg_shell_state
            .toplevel_surfaces()
            .last()
            .map(|top| top.wl_surface().clone());
        if self.front == next {
            return;
        }
        self.dismiss_menu();
        // The last guest window closed. Drop its host mirror as well, or the
        // compositor will keep displaying a stale, unresponsive frame.
        if next.is_none() {
            if let Some(host) = &mut self.host {
                host.close = true;
            }
        }
        self.front = next;
        self.dirty = true;
        if self.keyboard_active {
            self.seat.get_keyboard().unwrap().set_focus(
                self,
                self.front.clone(),
                SERIAL.next_serial(),
            );
        }
        if self.host.is_some() {
            self.motion(self.pos.0, self.pos.1, 0);
        }
    }

    fn dismiss_menu(&mut self) {
        if let Some(mut grab) = self.popup_grab.take() {
            if !grab.has_ended() {
                grab.ungrab(smithay::desktop::PopupUngrabStrategy::All);
                self.dirty = true;
            }
        }
    }

    fn focus(&mut self, active: bool) {
        self.keyboard_active = active;
        self.clipboard_focus(active);
        let k = self.seat.get_keyboard().unwrap();
        if !active {
            self.dismiss_menu();
            for key in k.pressed_keys() {
                k.input::<(), _>(
                    self,
                    key,
                    KeyState::Released,
                    SERIAL.next_serial(),
                    0,
                    |_, _, _| FilterResult::Forward,
                );
            }
        }
        let focus = self.front.clone().filter(|_| active);
        k.set_focus(self, focus, SERIAL.next_serial());
    }
    fn motion(&mut self, x: f64, y: f64, time: u32) {
        self.pos = (x, y);
        let pointer = self.seat.get_pointer().unwrap();
        // Hit-test the same tree we paint. Host events are already in logical
        // coordinates, including on Retina. Smithay subtracts the target origin.
        let focus = self.front.as_ref().and_then(|root| {
            layers(root)
                .find_map(|(surface, origin)| {
                    under_from_surface_tree(
                        &surface,
                        (x, y).into(),
                        origin,
                        WindowSurfaceType::TOPLEVEL | WindowSurfaceType::SUBSURFACE,
                    )
                })
                .map(|(surface, origin)| (surface, origin.to_f64()))
        });
        pointer.motion(
            self,
            focus,
            &MotionEvent {
                location: (x, y).into(),
                serial: SERIAL.next_serial(),
                time,
            },
        );
        pointer.frame(self);
    }
    fn pixel_size(&self) -> (i32, i32) {
        (self.size.0 * self.scale, self.size.1 * self.scale)
    }
    fn paint(&mut self, r: &mut PixmanRenderer, q: &QueueHandle<App>) -> ResultAny<()> {
        let dimensions = self.pixel_size();
        let scale = f64::from(self.scale);
        let Some(host) = self.host.as_mut() else {
            return Ok(());
        };
        if !host.configured || !self.dirty || host.busy >= 2 {
            return Ok(());
        }
        let Some(root) = self.front.as_ref() else {
            return Ok(());
        };
        let elements: Vec<WaylandSurfaceRenderElement<PixmanRenderer>> = layers(root)
            .flat_map(|(surface, origin)| {
                render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<PixmanRenderer>>(
                    r,
                    &surface,
                    origin.to_physical(self.scale),
                    scale,
                    1.,
                    Kind::Unspecified,
                )
            })
            .collect();
        if elements.is_empty() {
            return Ok(());
        }
        let (w, h) = dimensions;
        let mut image = r.create_buffer(Fourcc::Argb8888, dimensions.into())?;
        {
            let mut fb = r.bind(&mut image)?;
            let mut frame = r.render(&mut fb, dimensions.into(), Transform::Normal)?;
            let damage = [Rectangle::from_size(dimensions.into())];
            frame.clear(Color32F::new(0.1, 0.1, 0.1, 1.), &damage)?;
            draw_render_elements(&mut frame, scale, &elements, &damage)?;
            let _ = frame.finish()?;
        }
        // Pixman owns this initialized ARGB image. The drawing borrow has ended;
        // copy it before the image is dropped. Never pass guest buffer FDs upstream.
        let len = image.stride() * image.height();
        let pixels = unsafe { std::slice::from_raw_parts(image.data().cast::<u8>(), len) };
        let mut file = tempfile::tempfile()?;
        file.write_all(pixels)?;
        let pool = host.shm.create_pool(file.as_fd(), len as i32, q, ());
        let buffer = pool.create_buffer(
            0,
            w,
            h,
            image.stride() as i32,
            wl_shm::Format::Xrgb8888,
            q,
            (),
        );
        pool.destroy();
        let title = with_states(root, |s| {
            s.data_map
                .get::<XdgToplevelSurfaceData>()
                .unwrap()
                .lock()
                .unwrap()
                .title
                .clone()
        });
        if let Some(title) = title {
            host.top.set_title(title);
        }
        if host.surface.version() >= 3 {
            host.surface.set_buffer_scale(self.scale);
        }
        host.surface.attach(Some(&buffer), 0, 0);
        host.surface.damage(0, 0, self.size.0, self.size.1);
        host.surface.commit();
        host.sent += 1;
        host.busy += 1;
        self.dirty = false;
        Ok(())
    }
}
handler!(kb::WlKeyboard, kb::Event, |a, o, e, _q| {
    if a.host.as_ref().unwrap().keyboard.as_ref() != Some(o) {
        return;
    }
    match e {
        // Unlike add_keyboard, change_repeat_info takes the rate first.
        kb::Event::RepeatInfo { rate, delay } if rate >= 0 && delay >= 0 => {
            a.seat
                .get_keyboard()
                .unwrap()
                .change_repeat_info(rate, delay);
        }
        kb::Event::Enter { .. } => a.focus(true),
        kb::Event::Leave { .. } => a.focus(false),
        kb::Event::Key {
            key,
            state,
            time,
            serial,
            ..
        } => {
            a.clipboard_input(serial);
            let k = a.seat.get_keyboard().unwrap();
            let state = if state == wayland_client::WEnum::Value(kb::KeyState::Pressed) {
                KeyState::Pressed
            } else {
                KeyState::Released
            };
            k.input::<(), _>(
                a,
                (key + 8).into(),
                state,
                SERIAL.next_serial(),
                time,
                |_, _, _| FilterResult::Forward,
            );
        }
        _ => {}
    }
});
handler!(ptr::WlPointer, ptr::Event, |a, o, e, _q| {
    if a.host.as_ref().unwrap().pointer.as_ref() != Some(o) {
        return;
    }
    let p = a.seat.get_pointer().unwrap();
    match e {
        ptr::Event::Enter {
            surface_x,
            surface_y,
            ..
        } => a.motion(surface_x, surface_y, 0),
        ptr::Event::Motion {
            time,
            surface_x,
            surface_y,
        } => a.motion(surface_x, surface_y, time),
        ptr::Event::Button {
            button,
            state,
            time,
            serial,
            ..
        } => {
            a.clipboard_input(serial);
            let state = if state == wayland_client::WEnum::Value(ptr::ButtonState::Pressed) {
                // A bubble may have opened or closed under a stationary pointer.
                a.motion(a.pos.0, a.pos.1, time);
                ButtonState::Pressed
            } else {
                ButtonState::Released
            };
            p.button(
                a,
                &ButtonEvent {
                    button,
                    state,
                    time,
                    serial: SERIAL.next_serial(),
                },
            );
            p.frame(a);
        }
        ptr::Event::Axis { axis, value, time } => {
            let axis = if axis == wayland_client::WEnum::Value(ptr::Axis::VerticalScroll) {
                Axis::Vertical
            } else {
                Axis::Horizontal
            };
            p.axis(
                a,
                AxisFrame::new(time)
                    .source(AxisSource::Wheel)
                    .value(axis, value),
            );
            p.frame(a);
        }
        _ => {}
    }
});
fn main() -> ResultAny<()> {
    let path = std::path::PathBuf::from(std::env::var("XDG_RUNTIME_DIR")?).join("chrome-control");
    let cmd = std::env::args().nth(1).unwrap_or_default();
    if cmd != "serve" {
        if !matches!(cmd.as_str(), "status" | "show" | "hide") {
            return Err("use serve, show, hide or status".into());
        }
        let mut c = UnixStream::connect(path)?;
        c.write_all(cmd.as_bytes())?;
        c.shutdown(std::net::Shutdown::Write)?;
        let mut msg = String::new();
        c.read_to_string(&mut msg)?;
        println!("{msg}");
        if msg.starts_with("error") {
            std::process::exit(1)
        }
        return Ok(());
    }
    let listener = ListeningSocket::bind("chrome-private")?;
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    let control = UnixListener::bind(path)?;
    control.set_nonblocking(true)?;
    let mut display: Display<App> = Display::new()?;
    let dh = display.handle();
    let mut seats = SeatState::new();
    let mut seat = seats.new_wl_seat(&dh, "bridge");
    const REPEAT_DELAY_MS: i32 = 400;
    const REPEAT_RATE_HZ: i32 = 30;
    seat.add_keyboard(Default::default(), REPEAT_DELAY_MS, REPEAT_RATE_HZ)?;
    seat.add_pointer();
    let mut a = App {
        dh: dh.clone(),
        seat,
        seat_state: seats,
        compositor_state: CompositorState::new::<App>(&dh),
        xdg_shell_state: XdgShellState::new::<App>(&dh),
        popups: PopupManager::default(),
        popup_grab: None,
        data_device_state: DataDeviceState::new::<App>(&dh),
        shm_state: ShmState::new::<App>(&dh, vec![]),
        host: None,
        keyboard_active: false,
        front: None,
        scale: 1,
        dirty: true,
        size: (1120, 760),
        frames: 0,
        pos: (0., 0.),
    };
    let output = Output::new(
        "Chrome".into(),
        PhysicalProperties {
            size: (310, 210).into(),
            subpixel: Subpixel::Unknown,
            make: "SBX".into(),
            model: "Bridge".into(),
        },
    );
    let mode = Mode {
        size: a.size.into(),
        refresh: 60000,
    };
    output.change_current_state(
        Some(mode),
        Some(Transform::Normal),
        None,
        Some((0, 0).into()),
    );
    output.set_preferred(mode);
    let _global = output.create_global::<App>(&dh);
    let mut renderer = PixmanRenderer::new()?;
    let mut queue: Option<wayland_client::EventQueue<App>> = None;
    let start = Instant::now();
    loop {
        while let Some(stream) = listener.accept()? {
            display
                .handle()
                .insert_client(stream, Arc::new(ClientState::default()))?;
        }
        display.dispatch_clients(&mut a)?;
        a.popups.cleanup();
        a.sync_front();
        if let Ok((mut c, _)) = control.accept() {
            c.set_read_timeout(Some(Duration::from_millis(100)))?;
            let mut cmd = String::new();
            if (&mut c).take(16).read_to_string(&mut cmd).is_ok() {
                match cmd.as_str() {
                    "show" if a.front.is_none() => {
                        let _ = write!(c, "error: no Chromium window. Run sbx-chrome start first.");
                        continue;
                    }
                    "show" if a.host.is_none() => match Host::open() {
                        Ok((host, q)) => {
                            a.host = Some(host);
                            queue = Some(q);
                        }
                        Err(e) => {
                            let _ = write!(c, "error: {e}");
                            continue;
                        }
                    },
                    "hide" => {
                        a.focus(false);
                        queue = None;
                        a.host = None;
                    }
                    _ => {}
                }
                let view = match &a.host {
                    None => "hidden".into(),
                    Some(h) => format!(
                        "attached configured={} presented={} in_flight={}",
                        h.configured, h.sent, h.busy
                    ),
                };
                let _ = write!(
                    c,
                    "{view} windows={} commits={} size={:?} scale={} pixels={:?}",
                    a.xdg_shell_state.toplevel_surfaces().len(),
                    a.frames,
                    a.size,
                    a.scale,
                    a.pixel_size()
                );
            }
        }
        if let Some(q) = queue.as_mut() {
            let result = (|| -> ResultAny<()> {
                if let Some(guard) = q.prepare_read() {
                    let mut p = libc::pollfd {
                        fd: guard.connection_fd().as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    // One valid descriptor, zero timeout. Never block downstream dispatch on SBX.
                    if unsafe { libc::poll(&mut p, 1, 0) } > 0 {
                        tolerate_block(guard.read())?;
                    }
                }
                q.dispatch_pending(&mut a)?;
                let host = a.host.as_ref().unwrap();
                // Reuse the last density on reattach until the host replies.
                let scale = buffer_scale(host.preferred.unwrap_or(a.scale as u32 * 120), a.size);
                if scale != a.scale {
                    a.scale = scale;
                    let scaled = Mode {
                        size: (mode.size.w * scale, mode.size.h * scale).into(),
                        ..mode
                    };
                    output.change_current_state(
                        Some(scaled),
                        None,
                        Some(smithay::output::Scale::Integer(scale)),
                        None,
                    );
                    output.set_preferred(scaled);
                    a.dirty = true;
                }
                a.paint(&mut renderer, &q.handle())?;
                tolerate_block(q.flush())?;
                Ok(())
            })();
            if let Err(e) = result {
                eprintln!("host detached: {e}");
                a.host.as_mut().unwrap().close = true;
            }
            if a.host.as_ref().unwrap().close {
                a.focus(false);
                queue = None;
                a.host = None;
            }
        }
        let time = start.elapsed().as_millis() as u32;
        for top in a.xdg_shell_state.toplevel_surfaces() {
            output.enter(top.wl_surface());
            send_frames_surface_tree(top.wl_surface(), time);
        }
        for popup in a.xdg_shell_state.popup_surfaces() {
            output.enter(popup.wl_surface());
            send_frames_surface_tree(popup.wl_surface(), time);
        }
        display.flush_clients()?;
        std::thread::sleep(Duration::from_millis(if a.host.is_some() {
            12
        } else {
            33
        }));
    }
}
fn tolerate_block<T>(result: Result<T, wayland_client::backend::WaylandError>) -> ResultAny<()> {
    match result {
        Ok(_) => Ok(()),
        Err(wayland_client::backend::WaylandError::Io(e))
            if e.kind() == std::io::ErrorKind::WouldBlock =>
        {
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

#[test]
fn unchanged_seat_does_not_duplicate_listeners() {
    let mut slot = None;
    let (mut binds, mut releases) = (0, 0);
    for present in [true, true, true, false, false, true, true] {
        sync_device(
            &mut slot,
            present,
            || {
                binds += 1;
                binds
            },
            |_| releases += 1,
        );
    }
    assert_eq!((binds, releases, slot), (2, 1, Some(2)));
}
