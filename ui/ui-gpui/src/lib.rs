//! The GPUI desktop front end. It draws `client-core`'s presenter with `gpui-kit`'s components;
//! the views hold no rules of their own.

mod dialogs;
mod editor;
mod explorer;
mod highlight;
mod keys;
mod menus;
mod model;
mod results;
mod sidebar;
mod tabs;
mod theme;
mod widgets;
mod workbench;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use application::usecases::WindowLayout;
use client_core::presenter::Features;
use client_core::{Client, Notify};
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Entity, Pixels, Size, TitlebarOptions,
    WindowBounds, WindowOptions, point, px, size,
};

/// The actions of the menu bar.
pub use crate::menus::actions;
pub use crate::model::Model;
pub use crate::theme::Palette;
pub use crate::widgets::Assets;
pub use crate::workbench::Workbench;

/// Keeps the window's place and panel sizes; the shell stores them.
pub type SaveLayout = Rc<dyn Fn(&WindowLayout)>;

/// Everything the front end needs from the shell.
pub struct Setup {
    /// Builds the client; it is given the function that wakes the UI, which the backend calls
    /// after queuing an event.
    pub connect: Box<dyn FnOnce(Notify) -> Client>,
    pub layout: WindowLayout,
    pub save_layout: SaveLayout,
}

/// What this front end draws: exports, storage, backups and AI come in the second part of
/// milestone N6.
fn features() -> Features {
    Features {
        export: false,
        storage: false,
        backup: false,
        ai: false,
    }
}

const DEFAULT_SIZE: (f32, f32) = (1280., 800.);
const MIN_SIZE: Size<Pixels> = Size {
    width: px(760.),
    height: px(480.),
};

/// Where the window opens: as it was left, unless that is no longer on a screen.
fn window_bounds(layout: &WindowLayout, cx: &App) -> WindowBounds {
    let size_wanted = size(
        px(layout.width.unwrap_or(DEFAULT_SIZE.0)).max(MIN_SIZE.width),
        px(layout.height.unwrap_or(DEFAULT_SIZE.1)).max(MIN_SIZE.height),
    );
    let remembered = layout
        .x
        .zip(layout.y)
        .map(|(x, y)| Bounds::new(point(px(x), px(y)), size_wanted))
        .filter(|b| {
            let displays = cx.displays();
            // With no displays listed (as on Wayland) the compositor places the window.
            displays.is_empty()
                || displays.iter().any(|d| {
                    let shown = d.bounds().intersect(b);
                    shown.size.width >= px(100.) && shown.size.height >= px(100.)
                })
        });
    let bounds = remembered.unwrap_or_else(|| Bounds::centered(None, size_wanted, cx));
    if layout.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}

/// Initialises the component library. Call once before [`open`].
pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
    menus::init(cx);
}

/// Opens the main window. The returned model and workbench are what tests look at.
pub fn open(
    setup: Setup,
    cx: &mut App,
) -> gpui_kit::Task<gpui_kit::Result<(AnyWindowHandle, Entity<Workbench>)>> {
    let (wake, mut woken) = mpsc::unbounded::<()>();
    let notify: Notify = Arc::new(move || {
        let _ = wake.unbounded_send(());
    });
    let mut client = (setup.connect)(notify);
    client.presenter.features = features();
    client.flush();
    let model = cx.new(|_| Model::new(client));

    // The backend wakes this task; nothing polls.
    let events = model.downgrade();
    cx.spawn(async move |cx| {
        while woken.next().await.is_some() {
            // Several events may be waiting: they are taken in together.
            while woken.try_recv().is_ok() {}
            if events.update(cx, |model, cx| model.receive(cx)).is_err() {
                break;
            }
        }
    })
    .detach();

    let closing = model.clone();
    cx.on_app_quit(move |cx| {
        closing.update(cx, |model, _| model.close());
        async {}
    })
    .detach();

    let options = WindowOptions {
        window_bounds: Some(window_bounds(&setup.layout, cx)),
        window_min_size: Some(MIN_SIZE),
        titlebar: Some(TitlebarOptions {
            title: Some("Fathom".into()),
            ..TitlebarOptions::default()
        }),
        app_id: Some("fathom".into()),
        ..WindowOptions::default()
    };
    let (layout, save) = (setup.layout, setup.save_layout);
    gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| Workbench::new(model, layout, save, window, cx))
    })
}

/// Runs the application until its window is closed. Fails when no window can be opened.
pub fn run(setup: Setup) -> Result<(), String> {
    let failed: Rc<RefCell<Option<String>>> = Rc::default();
    let why = failed.clone();
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        init(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let opening = open(setup, cx);
        cx.spawn(async move |cx| {
            if let Err(e) = opening.await {
                why.replace(Some(format!("{e:#}")));
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    });
    match failed.take() {
        Some(why) => Err(format!("could not open the window: {why}")),
        None => Ok(()),
    }
}
