//! A hidden Win32 window may receive no WM_PAINT. Consume profile completions
//! and monitor changes on the window thread even when there is no frame.
use super::*;
use std::{
    cell::{OnceCell, RefCell},
    rc::{Rc, Weak},
    sync::atomic::{AtomicBool, Ordering},
};
use winit::platform::windows::EventLoopBuilderExtWindows;

#[derive(Clone, Default)]
pub(crate) struct NativeEvents(Rc<OnceCell<Listener>>);

struct Listener {
    desktop: Weak<RefCell<Desktop>>,
    ctx: Context,
    changed: Arc<AtomicBool>,
}

impl NativeEvents {
    pub(crate) fn hook(self) -> eframe::EventLoopBuilderHook {
        Box::new(move |builder| {
            builder.with_msg_hook(move |_| {
                if let Some(listener) = self.0.get() {
                    listener.dispatch();
                }
                false // Always let winit process the message.
            });
        })
    }

    pub(crate) fn attach(self, desktop: Desktop, ctx: Context) -> impl eframe::App {
        let changed = Arc::new(AtomicBool::new(true));
        let dirty = changed.clone();
        let wake = ctx.clone();
        *desktop
            .m
            .on_change
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(Box::new(move |_| {
            if !dirty.swap(true, Ordering::Release) {
                wake.request_repaint();
            }
        }));
        let app = NativeApp(Rc::new(RefCell::new(desktop)));
        self.0.get_or_init(|| Listener {
            desktop: Rc::downgrade(&app.0),
            ctx,
            changed,
        });
        app
    }
}

impl Listener {
    fn dispatch(&self) {
        let Some(desktop) = self.desktop.upgrade() else {
            return;
        };
        // Native dialogs can dispatch nested messages during an egui frame.
        let Ok(mut desktop) = desktop.try_borrow_mut() else {
            return;
        };
        let desktop = &mut *desktop;
        if desktop.inventory_startup.is_some() {
            desktop.poll_inventory(&self.ctx);
            if desktop.inventory_startup.is_none() {
                desktop.tailnets.tick(&self.ctx, &desktop.m, false);
                self.changed.store(true, Ordering::Release);
            }
        }
        if self.changed.swap(false, Ordering::Acquire)
            && let Some(tray) = &mut desktop.native_tray
        {
            tray.update(&desktop.m);
        }
    }
}

struct NativeApp(Rc<RefCell<Desktop>>);

impl eframe::App for NativeApp {
    fn raw_input_hook(&mut self, ctx: &Context, input: &mut egui::RawInput) {
        self.0.borrow_mut().raw_input_hook(ctx, input);
    }

    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.0.borrow_mut().update(ctx, frame);
    }
}
