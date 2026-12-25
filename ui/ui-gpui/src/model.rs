//! The one place the views reach the presenter. A view reads it to draw and changes it through
//! [`Model::act`], which sends the commands that produced and tells the other views.

use std::time::Instant;

use client_core::Client;
use client_core::presenter::Presenter;
use gpui_kit::{Context, EventEmitter, Task};

/// What kind of change the views are told about, so that large ones redraw only when they must.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Changed {
    /// Anything may have changed.
    All,
    /// Only the text or cursor of the editor.
    Editing,
}

pub struct Model {
    client: Client,
    /// Wakes up when a change to the tabs is due to be saved.
    save_timer: Option<Task<()>>,
    closed: bool,
}

impl EventEmitter<Changed> for Model {}

impl Model {
    pub(crate) fn new(client: Client) -> Self {
        Self {
            client,
            save_timer: None,
            closed: false,
        }
    }

    pub fn presenter(&self) -> &Presenter {
        &self.client.presenter
    }

    /// For the presenter's queries that fill a cache (suggestions, the editable table of a
    /// result): nothing a view shows changes, so no one is told.
    pub(crate) fn cached(&mut self) -> &mut Presenter {
        &mut self.client.presenter
    }

    /// For what a view drives while drawing (the debounce of inline suggestions): what it
    /// asks for is sent, and no view is told, as nothing they show changed by it.
    pub(crate) fn quietly<R>(&mut self, f: impl FnOnce(&mut Presenter) -> R) -> R {
        let out = f(&mut self.client.presenter);
        self.client.flush();
        out
    }

    /// Does something the user asked for.
    pub fn act<R>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Presenter) -> R) -> R {
        let out = f(&mut self.client.presenter);
        self.settle(Changed::All, cx);
        out
    }

    /// The user typed or moved the cursor in the editor.
    pub(crate) fn edit<R>(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Presenter) -> R,
    ) -> R {
        let out = f(&mut self.client.presenter);
        self.settle(Changed::Editing, cx);
        out
    }

    /// Takes in the events that have arrived. Called when the backend wakes the UI.
    pub fn receive(&mut self, cx: &mut Context<Self>) {
        self.client.receive();
        self.settle(Changed::All, cx);
    }

    fn settle(&mut self, changed: Changed, cx: &mut Context<Self>) {
        self.client.flush();
        self.schedule_save(cx);
        cx.emit(changed);
        cx.notify();
    }

    /// Nothing is drawn without a cause, so a change to the tabs that is not yet due to be
    /// saved needs a timer.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        let Some(wait) = self.client.presenter.tabs_save_in(Instant::now()) else {
            self.save_timer = None;
            return;
        };
        let timer = cx.background_executor().timer(wait);
        self.save_timer = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |model, cx| {
                model.client.flush();
                model.schedule_save(cx);
            });
        }));
    }

    /// The application is quitting: saves what is not saved yet and lets the backend finish.
    pub fn close(&mut self) {
        if !std::mem::replace(&mut self.closed, true) {
            self.client.presenter.flush_tabs();
            self.client.flush();
            self.client.close();
        }
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        self.close();
    }
}
