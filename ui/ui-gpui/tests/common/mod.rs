//! The application in a headless window over a scripted backend: tests press keys and click,
//! and look at what is shown and which commands were sent.
#![allow(dead_code, clippy::expect_used, clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use application::usecases::{HostInfo, UiPrefs, WindowLayout};
use client_core::keymap::Keymap;
use client_core::presenter::Dialog;
use client_core::{Client, Command, Event, Gateway, Notify, Presenter, SessionId, TabId};
use domain::{
    Catalog, Column, ConnectionId, ConnectionProfile, DataType, DatabaseInfo, DatabaseList,
    DatabaseModel, Dialect, DriverKind, ProviderId, QueryResult, ResultColumn, Schema, SchemaTree,
    Table, TableKind, Value,
};
use gpui_kit::test::{ElementSnapshot, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, ClipboardItem, Entity, HeadlessAppContext, Modifiers,
    MouseButton, PlatformInput, TestAppContext, Window,
};
use ui_gpui::{Setup, Workbench};

/// A backend that records what it is told and answers what the test says.
#[derive(Clone, Default)]
pub struct Backend {
    pub sent: Rc<RefCell<Vec<Command>>>,
    events: Rc<RefCell<VecDeque<Event>>>,
    pub closed: Rc<RefCell<bool>>,
}

impl Gateway for Backend {
    fn send(&self, command: Command) {
        self.sent.borrow_mut().push(command);
    }

    fn try_recv(&self) -> Option<Event> {
        self.events.borrow_mut().pop_front()
    }

    fn close(&mut self) {
        *self.closed.borrow_mut() = true;
    }
}

/// The two GPUI test contexts: one for behaviour, one that renders pixels.
pub trait Context {
    fn app<R>(&mut self, f: impl FnOnce(&mut App) -> R) -> R;
    fn in_window<R>(
        &mut self,
        window: AnyWindowHandle,
        f: impl FnOnce(&mut Window, &mut App) -> R,
    ) -> R;
    fn settle(&mut self);
    fn forward(&mut self, by: Duration);
}

impl Context for TestAppContext {
    fn app<R>(&mut self, f: impl FnOnce(&mut App) -> R) -> R {
        self.update(f)
    }

    fn in_window<R>(
        &mut self,
        window: AnyWindowHandle,
        f: impl FnOnce(&mut Window, &mut App) -> R,
    ) -> R {
        self.update_window(window, |_, window, cx| f(window, cx))
            .expect("the window is open")
    }

    fn settle(&mut self) {
        self.run_until_parked();
    }

    fn forward(&mut self, by: Duration) {
        self.executor().advance_clock(by);
    }
}

impl Context for HeadlessAppContext {
    fn app<R>(&mut self, f: impl FnOnce(&mut App) -> R) -> R {
        self.update(f)
    }

    fn in_window<R>(
        &mut self,
        window: AnyWindowHandle,
        f: impl FnOnce(&mut Window, &mut App) -> R,
    ) -> R {
        self.update_window(window, |_, window, cx| f(window, cx))
            .expect("the window is open")
    }

    fn settle(&mut self) {
        self.run_until_parked();
    }

    fn forward(&mut self, by: Duration) {
        self.advance_clock(by);
    }
}

pub struct Harness<'a, C: Context = TestAppContext> {
    pub cx: &'a mut C,
    pub backend: Backend,
    pub window: AnyWindowHandle,
    pub workbench: Entity<Workbench>,
    pub layouts: Rc<RefCell<Vec<WindowLayout>>>,
    notify: Notify,
}

/// The output of a task that the executor has already run to completion.
fn ready<T: 'static>(task: gpui_kit::Task<T>) -> T {
    use std::future::Future as _;
    let mut task = std::pin::pin!(task);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match task.as_mut().poll(&mut context) {
        std::task::Poll::Ready(output) => output,
        std::task::Poll::Pending => panic!("the task has not finished"),
    }
}

/// What a test may change about how the application starts.
pub struct Start {
    pub keys: Vec<(&'static str, &'static str)>,
    pub layout: WindowLayout,
    pub size: (f32, f32),
    pub host: Option<HostInfo>,
    /// The AI providers this machine has, and whether each needs a key.
    pub providers: Vec<(&'static str, bool)>,
}

impl Default for Start {
    fn default() -> Self {
        Self {
            keys: Vec::new(),
            layout: WindowLayout::default(),
            size: (1280., 800.),
            host: None,
            providers: Vec::new(),
        }
    }
}

/// The engines a test connects to: PostgreSQL with databases, SQLite without.
pub fn dialects() -> Vec<(DriverKind, Dialect)> {
    vec![
        (
            DriverKind::new("postgres"),
            Dialect {
                databases: DatabaseModel::Isolated,
                ..Dialect::ANSI
            },
        ),
        (DriverKind::new("sqlite"), Dialect::ANSI),
    ]
}

impl<'a, C: Context> Harness<'a, C> {
    pub fn new(cx: &'a mut C) -> Self {
        Self::start(cx, Start::default())
    }

    pub fn start(cx: &'a mut C, start: Start) -> Self {
        let backend = Backend::default();
        let layouts: Rc<RefCell<Vec<WindowLayout>>> = Rc::default();
        let wake: Rc<RefCell<Option<Notify>>> = Rc::default();
        let (gateway, woken, saved) = (backend.clone(), wake.clone(), layouts.clone());
        let mut layout = start.layout;
        layout.width.get_or_insert(start.size.0);
        layout.height.get_or_insert(start.size.1);
        let host = start.host;
        let providers: Vec<(ProviderId, bool)> = start
            .providers
            .iter()
            .map(|(id, needs_key)| (ProviderId::new(*id), *needs_key))
            .collect();
        let keys = start
            .keys
            .iter()
            .map(|(a, k)| ((*a).to_owned(), vec![(*k).to_owned()]))
            .collect();
        let opening = cx.app(|cx| {
            ui_gpui::init(cx);
            ui_gpui::open(
                Setup {
                    connect: Box::new(move |notify| {
                        *woken.borrow_mut() = Some(notify);
                        let mut presenter = Presenter::new(dialects(), providers);
                        presenter.set_keymap(Keymap::with_overrides(&keys));
                        if let Some(host) = host {
                            presenter.set_host(host);
                        }
                        Client::new(presenter, Box::new(gateway))
                    }),
                    layout,
                    save_layout: Rc::new(move |l| saved.borrow_mut().push(*l)),
                },
                cx,
            )
        });
        cx.settle();
        let (window, workbench) = ready(opening).expect("the window opens");
        let notify = wake.borrow().clone().expect("connected");
        let mut harness = Self {
            cx,
            backend,
            window,
            workbench,
            layouts,
            notify,
        };
        harness.draw();
        harness
    }

    /// Lets everything settle and draws.
    pub fn draw(&mut self) {
        for _ in 0..3 {
            self.cx.settle();
            self.window_update(|window, cx| window.render_frame(cx));
        }
    }

    pub fn window_update<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        self.cx.in_window(self.window, f)
    }

    /// The backend says something.
    pub fn event(&mut self, event: Event) {
        self.backend.events.borrow_mut().push_back(event);
        (self.notify)();
        self.draw();
    }

    pub fn advance(&mut self, by: Duration) {
        self.cx.forward(by);
        self.draw();
    }

    /// The commands sent since the last call.
    pub fn sent(&mut self) -> Vec<Command> {
        std::mem::take(&mut *self.backend.sent.borrow_mut())
    }

    /// [`Self::sent`] without the tabs saved by the way.
    pub fn asked(&mut self) -> Vec<Command> {
        let mut sent = self.sent();
        sent.retain(|c| !matches!(c, Command::SaveTabs { .. }));
        sent
    }

    pub fn presenter<R>(&mut self, f: impl FnOnce(&Presenter) -> R) -> R {
        let workbench = self.workbench.clone();
        self.cx
            .app(|cx| f(workbench.read(cx).model().read(cx).presenter()))
    }

    // ---- looking --------------------------------------------------------------------------

    pub fn try_find(&mut self, id: &'static str) -> Option<ElementSnapshot> {
        self.window_update(|window, _| window.try_find(id))
    }

    pub fn shows_id(&mut self, id: &'static str) -> bool {
        self.try_find(id).is_some_and(|e| e.visible())
    }

    /// The accessibility label of the element with an id.
    pub fn label(&mut self, id: &'static str) -> String {
        self.window_update(|window, _| window.find(id).label().unwrap_or_default().to_owned())
    }

    pub fn labelled(&mut self, label: &str) -> Vec<ElementSnapshot> {
        self.window_update(|window, _| window.find_all_by_label(label))
            .into_iter()
            .filter(ElementSnapshot::visible)
            .collect()
    }

    pub fn shows(&mut self, label: &str) -> bool {
        !self.labelled(label).is_empty()
    }

    /// Every visible label, for a failing test to say what was there.
    pub fn labels(&mut self) -> Vec<String> {
        self.window_update(|window, _| {
            window
                .elements()
                .into_iter()
                .filter(ElementSnapshot::visible)
                .filter_map(|e| e.label().map(str::to_owned))
                .collect()
        })
    }

    pub fn clipboard(&mut self) -> String {
        self.cx
            .app(|cx| {
                cx.read_from_clipboard()
                    .and_then(|c: ClipboardItem| c.text())
            })
            .unwrap_or_default()
    }

    // ---- doing ----------------------------------------------------------------------------

    pub fn click(&mut self, id: &'static str) {
        self.window_update(|window, cx| window.click(id, cx));
        self.draw();
    }

    fn point_of(&mut self, label: &str) -> gpui_kit::Point<gpui_kit::Pixels> {
        let found = self.labelled(label);
        match found.first() {
            Some(e) => e.bounds().center(),
            None => panic!("nothing is labelled `{label}`; shown: {:#?}", self.labels()),
        }
    }

    /// Clicks the first visible element with this label.
    pub fn press_on(&mut self, label: &str) {
        self.pointer(label, MouseButton::Left, 1);
    }

    /// Clicks the leftmost element with this label: an entry of the explorer's menu, where a
    /// button of the results is called the same.
    pub fn press_on_leftmost(&mut self, label: &str) {
        let at = self
            .labelled(label)
            .iter()
            .map(|e| e.bounds().center())
            .min_by(|a, b| f32::from(a.x).total_cmp(&f32::from(b.x)));
        match at {
            Some(at) => self.click_point(at, MouseButton::Left, 1),
            None => panic!("nothing is labelled `{label}`"),
        }
    }

    pub fn right_click_on(&mut self, label: &str) {
        self.pointer(label, MouseButton::Right, 1);
    }

    /// Clicks with Control (Command on macOS) held.
    pub fn command_click_on(&mut self, label: &str) {
        let at = self.point_of(label);
        let modifiers = if cfg!(target_os = "macos") {
            Modifiers::command()
        } else {
            Modifiers::control()
        };
        self.window_update(|window, cx| {
            window.render_frame(cx);
            window.dispatch_event(
                PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                    position: at,
                    button: MouseButton::Left,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.render_frame(cx);
            window.dispatch_event(
                PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                    position: at,
                    button: MouseButton::Left,
                    modifiers,
                    click_count: 1,
                }),
                cx,
            );
        });
        self.draw();
    }

    pub fn double_click_on(&mut self, label: &str) {
        self.pointer(label, MouseButton::Left, 2);
    }

    fn pointer(&mut self, label: &str, button: MouseButton, clicks: usize) {
        let at = self.point_of(label);
        self.click_point(at, button, clicks);
    }

    pub fn click_point(
        &mut self,
        at: gpui_kit::Point<gpui_kit::Pixels>,
        button: MouseButton,
        clicks: usize,
    ) {
        self.window_update(|window, cx| {
            window.render_frame(cx);
            window.dispatch_event(
                PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                    position: at,
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }),
                cx,
            );
        });
        self.draw();
        for n in 1..=clicks {
            self.window_update(|window, cx| {
                window.dispatch_event(
                    PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                        position: at,
                        button,
                        modifiers: Modifiers::default(),
                        click_count: n,
                        first_mouse: false,
                    }),
                    cx,
                );
                window.render_frame(cx);
                window.dispatch_event(
                    PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                        position: at,
                        button,
                        modifiers: Modifiers::default(),
                        click_count: n,
                    }),
                    cx,
                );
            });
        }
        self.draw();
    }

    pub fn hover_on(&mut self, label: &str) {
        let at = self.point_of(label);
        self.window_update(|window, cx| {
            window.dispatch_event(
                PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                    position: at,
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }),
                cx,
            );
        });
        self.draw();
    }

    /// Turns the wheel over an element: a negative `dy` shows what is further down.
    pub fn scroll_on(&mut self, label: &str, dy: f32) {
        let at = self.point_of(label);
        self.window_update(|window, cx| {
            window.dispatch_event(
                PlatformInput::Scroll(gpui_kit::ScrollEvent {
                    position: at,
                    delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                        gpui_kit::px(0.),
                        gpui_kit::px(dy),
                    )),
                    ..Default::default()
                }),
                cx,
            );
        });
        self.draw();
    }

    /// Points at a place in the editor's text, from its top left corner.
    pub fn hover_on_editor(&mut self, x: f32, y: f32) {
        let origin =
            self.window_update(|window, _| window.find_by_label("SQL editor").bounds().origin);
        let at = origin + gpui_kit::point(gpui_kit::px(x), gpui_kit::px(y));
        self.window_update(|window, cx| {
            window.dispatch_event(
                PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                    position: at,
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }),
                cx,
            );
        });
        self.draw();
        self.advance(Duration::from_secs(1));
    }

    /// Presses a key, such as "ctrl-enter".
    pub fn key(&mut self, key: &str) {
        self.window_update(|window, cx| window.press(key, cx));
        self.draw();
    }

    /// Types where the keyboard is.
    pub fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            let c = c.to_string();
            self.window_update(|window, cx| window.input(&c, cx));
            self.draw();
        }
    }

    // ---- a server ---------------------------------------------------------------------------

    /// The saved connections arrive, with the settings of a first start.
    pub fn loaded(&mut self, connections: Vec<ConnectionProfile>) {
        self.event(Event::Connections(Ok(connections)));
        self.event(Event::UiPrefs(Ok(UiPrefs::default())));
        self.sent();
    }

    /// Connects to a PostgreSQL server with two databases, clicking it in the explorer.
    pub fn connected(&mut self) -> Server {
        let profile = postgres("Warehouse");
        let id = profile.id;
        self.loaded(vec![profile]);
        self.press_on("Warehouse, postgres \u{00B7} Disconnected");
        let sent = self.sent();
        assert!(
            matches!(sent.as_slice(), [Command::Connect(c)] if *c == id),
            "{sent:?}"
        );
        self.event(Event::Connected {
            connection: id,
            result: Ok(SessionId(1)),
        });
        self.event(Event::Databases {
            session: SessionId(1),
            result: Ok(databases()),
        });
        self.event(Event::Schema {
            session: SessionId(1),
            result: Ok(shop()),
        });
        self.event(Event::Tabs {
            connection: id,
            result: Ok(Vec::new()),
        });
        let tab = self.presenter(|p| p.selected).expect("a tab is open");
        self.sent();
        Server { id, tab }
    }

    /// What the editor of the selected tab holds.
    pub fn text(&mut self) -> String {
        self.presenter(|p| p.selected_tab().map(|t| t.text.clone()))
            .unwrap_or_default()
    }

    /// The questions and forms on screen.
    pub fn dialog(&mut self) -> Option<Dialog> {
        self.presenter(Presenter::top_dialog)
    }

    /// Runs what is typed and answers with a result.
    pub fn run(&mut self, server: &Server, sql: &str, result: QueryResult) {
        self.type_text(sql);
        self.key("ctrl-enter");
        self.event(Event::QueryFinished {
            tab: server.tab,
            result: Ok(result),
        });
        self.sent();
    }
}

pub struct Server {
    pub id: ConnectionId,
    pub tab: TabId,
}

pub fn postgres(name: &str) -> ConnectionProfile {
    let mut p = ConnectionProfile::new(name, DriverKind::new("postgres"), "db.local");
    p.port = Some(5432);
    p.database = Some("shop".into());
    p
}

pub fn databases() -> DatabaseList {
    let db = |name: &str, system: bool, accessible: bool| DatabaseInfo {
        name: name.into(),
        system,
        accessible,
    };
    DatabaseList {
        current: Some("shop".into()),
        databases: vec![
            db("shop", false, true),
            db("archive", false, true),
            db("locked", false, false),
            db("template1", true, true),
        ],
    }
}

fn column(name: &str, data_type: &str, nullable: bool) -> Column {
    Column {
        name: name.into(),
        data_type: DataType::new(data_type),
        nullable,
        default: None,
    }
}

pub fn shop() -> SchemaTree {
    let mut customers = Table::new("customers", TableKind::Table);
    customers.columns = vec![
        column("id", "int4", false),
        column("name", "text", false),
        column("plan", "text", true),
    ];
    customers.primary_key = vec!["id".into()];
    let mut orders = Table::new("orders", TableKind::Table);
    orders.columns = vec![
        column("id", "int4", false),
        column("customer_id", "int4", false),
        column("total", "numeric", true),
    ];
    orders.primary_key = vec!["id".into()];
    let mut recent = Table::new("recent_orders", TableKind::View);
    recent.columns = vec![column("id", "int4", true)];
    SchemaTree {
        search_path: vec!["public".into()],
        catalogs: vec![Catalog {
            name: "shop".into(),
            schemas: vec![Schema {
                name: "public".into(),
                tables: vec![customers, orders, recent],
            }],
        }],
    }
}

/// A folder declared in `fathom.toml` and a bucket added in the app.
pub fn destinations() -> Event {
    let destination = |name: &str, kind: &str, location: &str, editable: bool| {
        application::registry::DestinationInfo {
            name: name.into(),
            kind: kind.into(),
            location: location.into(),
            editable,
            settings: Default::default(),
        }
    };
    Event::Destinations {
        items: vec![
            destination("Archive", "s3", "s3://archive", true),
            destination("Local exports", "local", "/srv/exports", false),
        ],
        problems: Vec::new(),
        kinds: vec!["local".into(), "s3".into()],
    }
}

pub fn customers() -> QueryResult {
    let row = |id: i64, name: &str, plan: Option<&str>| {
        vec![
            Value::Int(id),
            Value::Text(name.into()),
            plan.map_or(Value::Null, |p| Value::Text(p.into())),
        ]
    };
    QueryResult {
        columns: ["id", "name", "plan"]
            .into_iter()
            .zip(["int4", "text", "text"])
            .map(|(name, t)| ResultColumn {
                name: name.into(),
                data_type: DataType::new(t),
            })
            .collect(),
        rows: vec![
            row(1, "Olivia", Some("pro")),
            row(2, "Noah", Some("free")),
            row(3, "Emma", None),
        ],
        elapsed: Duration::from_millis(12),
        ..QueryResult::empty()
    }
}
