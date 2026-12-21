//! Linux shell: winit (X11 + Wayland) window with softbuffer presentation around the shared `App`.
use crate::app::*;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::ModifiersState;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key as WKey, NamedKey};
use winit::platform::wayland::WindowAttributesExtWayland;
use winit::platform::x11::WindowAttributesExtX11;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{CursorIcon, Fullscreen, ResizeDirection, Window, WindowId};

type Ctx = softbuffer::Context<Arc<Window>>;
type Surf = softbuffer::Surface<Arc<Window>, Arc<Window>>;

struct Shell {
    app: App,
    win: Option<Arc<Window>>,
    _ctx: Option<Ctx>,
    surf: Option<Surf>,
    btns: u8,
    mods: ModifiersState,
    mouse: (f32, f32),
    cursor: CursorIcon,
    /// softbuffer only carries alpha on X11 (with a compositor); Wayland buffers are opaque.
    round: bool,
    args: Option<Args>,
    updater: bool,
}

/// Soft transparent corners (premultiplied ARGB).
fn round_corners(buf: &mut [u32], w: usize, h: usize, r: f32) {
    let ri = r.ceil() as usize;
    if w < ri * 2 || h < ri * 2 {
        return;
    }
    for cy in 0..ri {
        for cx in 0..ri {
            // distance from the arc centre, in the top-left corner frame
            let dx = r - (cx as f32 + 0.5);
            let dy = r - (cy as f32 + 0.5);
            let d = (dx * dx + dy * dy).sqrt();
            let cov = (r - d + 0.5).clamp(0.0, 1.0);
            if cov >= 1.0 {
                continue;
            }
            let a = (cov * 255.0 + 0.5) as u32;
            for (x, y) in [(cx, cy), (w - 1 - cx, cy), (cx, h - 1 - cy), (w - 1 - cx, h - 1 - cy)] {
                let p = &mut buf[y * w + x];
                let ch = |sh: u32| (((*p >> sh) & 255) * a + 127) / 255;
                *p = a << 24 | ch(16) << 16 | ch(8) << 8 | ch(0);
            }
        }
    }
}

fn fkey(n: NamedKey) -> Option<u8> {
    Some(match n {
        NamedKey::F1 => 1,
        NamedKey::F2 => 2,
        NamedKey::F3 => 3,
        NamedKey::F4 => 4,
        NamedKey::F5 => 5,
        NamedKey::F6 => 6,
        NamedKey::F7 => 7,
        NamedKey::F8 => 8,
        NamedKey::F9 => 9,
        NamedKey::F10 => 10,
        NamedKey::F11 => 11,
        NamedKey::F12 => 12,
        _ => return None,
    })
}

fn dir_of(e: Edge) -> ResizeDirection {
    match e {
        Edge::N => ResizeDirection::North,
        Edge::S => ResizeDirection::South,
        Edge::E => ResizeDirection::East,
        Edge::W => ResizeDirection::West,
        Edge::NE => ResizeDirection::NorthEast,
        Edge::NW => ResizeDirection::NorthWest,
        Edge::SE => ResizeDirection::SouthEast,
        Edge::SW => ResizeDirection::SouthWest,
    }
}

fn cursor_of(e: Edge) -> CursorIcon {
    match e {
        Edge::N | Edge::S => CursorIcon::NsResize,
        Edge::E | Edge::W => CursorIcon::EwResize,
        Edge::NE | Edge::SW => CursorIcon::NeswResize,
        Edge::NW | Edge::SE => CursorIcon::NwseResize,
    }
}

impl Shell {
    fn redraw(&mut self) {
        let (Some(win), Some(surf)) = (self.win.as_ref(), self.surf.as_mut()) else { return };
        let size = win.inner_size();
        let (w, h) = (size.width, size.height);
        let (Some(nw), Some(nh)) = (NonZeroU32::new(w), NonZeroU32::new(h)) else { return };
        if surf.resize(nw, nh).is_err() {
            return;
        }
        let Ok(mut buf) = surf.buffer_mut() else { return };
        self.app.resize(w as i32, h as i32);
        self.app.draw(&mut buf[..]);
        if self.round && !self.app.maximized && !self.app.fullscreen {
            round_corners(&mut buf[..], w as usize, h as usize, 10.0 * self.app.s);
        }
        let _ = buf.present();
    }

    /// Run requested window operations and sync state back to the core.
    fn after(&mut self, el: &ActiveEventLoop) {
        let Some(win) = self.win.clone() else { return };
        let cmds = std::mem::take(&mut self.app.cmds);
        for c in cmds {
            match c {
                Cmd::Minimize => win.set_minimized(true),
                Cmd::ToggleMaximize => win.set_maximized(!win.is_maximized()),
                Cmd::ToggleFullscreen => {
                    let fs = if win.fullscreen().is_some() { None } else { Some(Fullscreen::Borderless(None)) };
                    win.set_fullscreen(fs);
                }
                Cmd::Close => el.exit(),
                Cmd::DragWindow => {
                    let _ = win.drag_window();
                }
                Cmd::DragResize(e) => {
                    let _ = win.drag_resize_window(dir_of(e));
                }
                Cmd::SetTitle(t) => win.set_title(&t),
                Cmd::OpenDialog => {
                    if let Some(p) = crate::plat::pick_file() {
                        self.app.open(p);
                    }
                }
                Cmd::OpenUrl(u) => crate::plat::open_url(&u),
                Cmd::SetClipboard(t) => crate::plat::set_clipboard(&t),
                Cmd::ResizeLogical(w, h) => {
                    let _ = win.request_inner_size(LogicalSize::new(w as f64, h as f64));
                }
                Cmd::BeginUpdate => match crate::update::launch_updater() {
                    Ok(()) => el.exit(),
                    Err(e) => eprintln!("update: {}", e),
                },
            }
        }
        self.app.maximized = win.is_maximized();
        self.app.fullscreen = win.fullscreen().is_some();
        if self.app.dirty {
            win.request_redraw();
        }
    }

    fn update_cursor(&mut self) {
        let Some(win) = self.win.as_ref() else { return };
        let want = if !self.app.maximized && !self.app.fullscreen {
            self.app.edge_at(self.mouse.0, self.mouse.1).map(cursor_of).unwrap_or(CursorIcon::Default)
        } else {
            CursorIcon::Default
        };
        if want != self.cursor {
            self.cursor = want;
            win.set_cursor(want);
        }
    }
}

impl ApplicationHandler<()> for Shell {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.win.is_some() {
            return;
        }
        let isz = self.app.initial_size();
        let mut attrs = Window::default_attributes()
            .with_title(APP_NAME)
            .with_inner_size(LogicalSize::new(isz.0 as f64, isz.1 as f64))
            .with_resizable(!self.updater)
            .with_min_inner_size(if self.updater { LogicalSize::new(459.0, 198.0) } else { LogicalSize::new(520.0, 300.0) })
            .with_decorations(false)
            .with_transparent(true);
        attrs = WindowAttributesExtX11::with_name(attrs, APP_ID, APP_ID);
        attrs = WindowAttributesExtWayland::with_name(attrs, APP_ID, APP_ID);
        let win = Arc::new(el.create_window(attrs).expect("could not create a window"));
        self.round = std::env::var_os("GIFVIEW_NO_ROUND").is_none()
            && win.window_handle().map(|h| matches!(h.as_raw(), RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_))).unwrap_or(false);
        let ctx = softbuffer::Context::new(win.clone()).expect("softbuffer context");
        let surf = softbuffer::Surface::new(&ctx, win.clone()).expect("softbuffer surface");
        self.app.set_scale(win.scale_factor() as f32);
        let sz = win.inner_size();
        self.app.resize(sz.width as i32, sz.height as i32);
        if let Some(a) = self.args.take() {
            self.app.start(a);
        }
        self._ctx = Some(ctx);
        self.surf = Some(surf);
        self.win = Some(win.clone());
        self.after(el);
        win.request_redraw();
    }

    fn user_event(&mut self, el: &ActiveEventLoop, _: ()) {
        self.app.pump();
        self.after(el);
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, ev: WindowEvent) {
        match ev {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(sz) => {
                self.app.resize(sz.width as i32, sz.height as i32);
                self.app.minimized = sz.width == 0 || sz.height == 0;
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => self.app.set_scale(scale_factor as f32),
            WindowEvent::RedrawRequested => self.redraw(),
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse = (position.x as f32, position.y as f32);
                self.app.mouse_move(self.mouse.0, self.mouse.1, self.btns);
                self.update_cursor();
            }
            WindowEvent::CursorLeft { .. } => self.app.mouse_leave(),
            WindowEvent::MouseInput { state, button, .. } => {
                let (b, bit) = match button {
                    MouseButton::Left => (MouseBtn::Left, BTN_LEFT),
                    MouseButton::Right => (MouseBtn::Right, BTN_RIGHT),
                    MouseButton::Middle => (MouseBtn::Middle, BTN_MIDDLE),
                    _ => return,
                };
                let (x, y) = self.mouse;
                if state == ElementState::Pressed {
                    self.btns |= bit;
                    self.app.mouse_down(x, y, b);
                } else {
                    self.btns &= !bit;
                    self.app.mouse_up(x, y, b);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let notches = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 50.0,
                };
                self.app.wheel(self.mouse.0, self.mouse.1, notches);
            }
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    let k = match event.logical_key.as_ref() {
                        WKey::Named(NamedKey::ArrowLeft) => Some(Key::Left),
                        WKey::Named(NamedKey::ArrowRight) => Some(Key::Right),
                        WKey::Named(NamedKey::Space) => Some(Key::Space),
                        WKey::Named(NamedKey::Escape) => Some(Key::Escape),
                        WKey::Named(NamedKey::Backspace) => Some(Key::Backspace),
                        WKey::Named(NamedKey::Enter) => Some(Key::Enter),
                        WKey::Named(n) => fkey(n).map(Key::F),
                        WKey::Character(c) => c.chars().next().map(|c| Key::Char(c.to_ascii_uppercase())),
                        _ => None,
                    };
                    let m = Mods { ctrl: self.mods.control_key(), alt: self.mods.alt_key(), shift: self.mods.shift_key() };
                    if let Some(k) = k {
                        self.app.key(k, m, event.repeat);
                    }
                    if !m.ctrl && !m.alt {
                        if let Some(t) = &event.text {
                            self.app.text(t.as_str());
                        }
                    }
                }
            }
            WindowEvent::DroppedFile(p) => self.app.open(p),
            _ => {}
        }
        self.after(el);
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let now = Instant::now();
        self.app.pump();
        self.app.tick(now);
        self.after(el);
        match self.app.next_wake(now) {
            Some(d) => el.set_control_flow(ControlFlow::WaitUntil(now + d)),
            None => el.set_control_flow(ControlFlow::Wait),
        }
    }
}

pub fn run(args: Args) {
    let el = EventLoop::<()>::with_user_event().build().expect("event loop");
    let proxy = el.create_proxy();
    let waker: Waker = Arc::new(move || {
        let _ = proxy.send_event(());
    });
    let mut shell = Shell {
        app: App::new(waker),
        win: None,
        _ctx: None,
        surf: None,
        btns: 0,
        mods: ModifiersState::empty(),
        mouse: (0.0, 0.0),
        cursor: CursorIcon::Default,
        round: false,
        updater: args.updater.is_some(),
        args: Some(args),
    };
    el.run_app(&mut shell).expect("event loop failed");
}
