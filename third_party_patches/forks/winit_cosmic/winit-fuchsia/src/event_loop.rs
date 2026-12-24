// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::Instant;

use winit_core::application::ApplicationHandler;
use winit_core::cursor::{CustomCursor, CustomCursorSource};
use winit_core::error::{EventLoopError, NotSupportedError, RequestError};
use winit_core::event::StartCause;
use winit_core::event_loop::{
    ActiveEventLoop as RootActiveEventLoop, ControlFlow, DeviceEvents,
    EventLoopProxy as CoreEventLoopProxy, EventLoopProxyProvider,
    OwnedDisplayHandle as CoreOwnedDisplayHandle,
};
use winit_core::window::{Theme, Window as CoreWindow};

use crate::window::Window;
use crate::{Injected, send_injected, take_receiver};

#[derive(Debug)]
pub struct EventLoop {
    window_target: ActiveEventLoop,
    receiver: Receiver<Injected>,
}

impl EventLoop {
    pub fn new(_: &PlatformSpecificEventLoopAttributes) -> Result<Self, EventLoopError> {
        // The injection channel is created lazily (so the runtime may register
        // events before the loop exists). Taking the receiver a second time
        // means an `EventLoop` already exists.
        let receiver = take_receiver().ok_or(EventLoopError::RecreationAttempt)?;
        Ok(Self {
            window_target: ActiveEventLoop {
                control_flow: Cell::new(ControlFlow::default()),
                exit: Cell::new(false),
            },
            receiver,
        })
    }

    fn dispatch<A: ApplicationHandler>(
        app: &mut A,
        window_target: &ActiveEventLoop,
        injected: Injected,
    ) {
        match injected {
            Injected::Window(id, event) => app.window_event(window_target, id, event),
            Injected::Device(event) => app.device_event(window_target, None, event),
            Injected::ProxyWake => app.proxy_wake_up(window_target),
            Injected::Call(f) => f(),
        }
    }

    pub fn run_app_on_demand<A: ApplicationHandler>(
        &mut self,
        mut app: A,
    ) -> Result<(), EventLoopError> {
        let mut start_cause = StartCause::Init;
        loop {
            app.new_events(&self.window_target, start_cause);

            if start_cause == StartCause::Init {
                app.can_create_surfaces(&self.window_target);
            }

            // Drain everything currently queued without blocking.
            loop {
                match self.receiver.try_recv() {
                    Ok(ev) => Self::dispatch(&mut app, &self.window_target, ev),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.window_target.exit();
                        break;
                    },
                }
            }

            app.about_to_wait(&self.window_target);

            if self.window_target.exiting() {
                break;
            }

            match self.window_target.control_flow() {
                ControlFlow::Poll => {
                    start_cause = StartCause::Poll;
                },
                ControlFlow::Wait => {
                    match self.receiver.recv() {
                        Ok(ev) => Self::dispatch(&mut app, &self.window_target, ev),
                        Err(_) => self.window_target.exit(),
                    }
                    start_cause = StartCause::WaitCancelled {
                        start: Instant::now(),
                        requested_resume: None,
                    };
                },
                ControlFlow::WaitUntil(instant) => {
                    let start = Instant::now();
                    if instant <= start {
                        start_cause =
                            StartCause::ResumeTimeReached { start, requested_resume: instant };
                    } else {
                        match self.receiver.recv_timeout(instant - start) {
                            Ok(ev) => {
                                Self::dispatch(&mut app, &self.window_target, ev);
                                start_cause = StartCause::WaitCancelled {
                                    start,
                                    requested_resume: Some(instant),
                                };
                            },
                            Err(RecvTimeoutError::Timeout) => {
                                start_cause = StartCause::ResumeTimeReached {
                                    start,
                                    requested_resume: instant,
                                };
                            },
                            Err(RecvTimeoutError::Disconnected) => {
                                self.window_target.exit();
                                start_cause = StartCause::WaitCancelled {
                                    start,
                                    requested_resume: Some(instant),
                                };
                            },
                        }
                    }
                },
            }
        }

        // Camellia A8 phase 2b: hold the process open while a window the
        // application just closed is still fading out on screen.
        crate::run_exit_barrier();

        Ok(())
    }

    pub fn window_target(&self) -> &dyn RootActiveEventLoop {
        &self.window_target
    }
}

#[derive(Debug)]
pub struct ActiveEventLoop {
    control_flow: Cell<ControlFlow>,
    exit: Cell<bool>,
}

impl RootActiveEventLoop for ActiveEventLoop {
    fn create_proxy(&self) -> CoreEventLoopProxy {
        CoreEventLoopProxy::new(Arc::new(EventLoopProxy))
    }

    fn create_window(
        &self,
        window_attributes: winit_core::window::WindowAttributes,
    ) -> Result<Box<dyn CoreWindow>, RequestError> {
        Ok(Box::new(Window::new(self, window_attributes)?))
    }

    fn create_custom_cursor(&self, _: CustomCursorSource) -> Result<CustomCursor, RequestError> {
        Err(NotSupportedError::new("create_custom_cursor is not supported").into())
    }

    fn available_monitors(&self) -> Box<dyn Iterator<Item = winit_core::monitor::MonitorHandle>> {
        Box::new(std::iter::empty())
    }

    fn system_theme(&self) -> Option<Theme> {
        None
    }

    fn primary_monitor(&self) -> Option<winit_core::monitor::MonitorHandle> {
        None
    }

    fn listen_device_events(&self, _allowed: DeviceEvents) {}

    fn set_control_flow(&self, control_flow: ControlFlow) {
        self.control_flow.set(control_flow)
    }

    fn control_flow(&self) -> ControlFlow {
        self.control_flow.get()
    }

    fn exit(&self) {
        self.exit.set(true);
    }

    fn exiting(&self) -> bool {
        self.exit.get()
    }

    fn owned_display_handle(&self) -> CoreOwnedDisplayHandle {
        CoreOwnedDisplayHandle::new(Arc::new(OwnedDisplayHandle))
    }

    fn rwh_06_handle(&self) -> &dyn rwh_06::HasDisplayHandle {
        self
    }
}

impl rwh_06::HasDisplayHandle for ActiveEventLoop {
    fn display_handle(&self) -> Result<rwh_06::DisplayHandle<'_>, rwh_06::HandleError> {
        let raw = rwh_06::RawDisplayHandle::Fuchsia(rwh_06::FuchsiaDisplayHandle::new());
        unsafe { Ok(rwh_06::DisplayHandle::borrow_raw(raw)) }
    }
}

#[derive(Debug)]
pub struct EventLoopProxy;

impl EventLoopProxyProvider for EventLoopProxy {
    fn wake_up(&self) {
        send_injected(Injected::ProxyWake);
    }
}

impl Unpin for EventLoopProxy {}

#[derive(Clone)]
pub(crate) struct OwnedDisplayHandle;

impl rwh_06::HasDisplayHandle for OwnedDisplayHandle {
    fn display_handle(&self) -> Result<rwh_06::DisplayHandle<'_>, rwh_06::HandleError> {
        let raw = rwh_06::RawDisplayHandle::Fuchsia(rwh_06::FuchsiaDisplayHandle::new());
        unsafe { Ok(rwh_06::DisplayHandle::borrow_raw(raw)) }
    }
}

#[derive(Default, Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct PlatformSpecificEventLoopAttributes {}
