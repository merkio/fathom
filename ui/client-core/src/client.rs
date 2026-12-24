//! The seam between a front end and whatever executes its commands.

use std::sync::Arc;

use crate::bridge::{Command, Event};
use crate::presenter::Presenter;

/// Called by a backend after it queued an event, so the UI can wake up and poll (egui's
/// `request_repaint`, a browser's `requestAnimationFrame`, ...).
pub type Notify = Arc<dyn Fn() + Send + Sync>;

/// Carries commands to a backend and events back. Never blocks.
///
/// Implemented by `backend-local` (use cases in this process) and `backend-remote` (a server
/// speaking the wire protocol). Not `Send`: a browser's WebSocket handle cannot move threads, and a
/// front end polls its gateway from its own thread anyway.
pub trait Gateway {
    /// Queues a command for the backend.
    fn send(&self, command: Command);
    /// The next event from the backend, if one has arrived.
    fn try_recv(&self) -> Option<Event>;
    /// The front end is quitting: a backend in this process stops its jobs and removes what
    /// they left unfinished. May block for a few seconds.
    fn close(&mut self) {}
}

/// A presenter connected to a backend. A front end calls [`Client::pump`] once per frame and
/// draws `client.presenter`.
pub struct Client {
    pub presenter: Presenter,
    gateway: Box<dyn Gateway>,
}

impl Client {
    pub fn new(presenter: Presenter, gateway: Box<dyn Gateway>) -> Self {
        Self { presenter, gateway }
    }

    /// Delivers arrived events to the presenter. Call before drawing.
    pub fn receive(&mut self) {
        while let Some(event) = self.gateway.try_recv() {
            self.presenter.handle(event);
        }
    }

    /// See [`Gateway::close`].
    pub fn close(&mut self) {
        self.gateway.close();
    }

    /// Sends the commands the presenter produced. Call after drawing.
    pub fn flush(&mut self) {
        for command in self.presenter.take_commands() {
            self.gateway.send(command);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use super::*;

    /// A gateway that records commands and replays queued events.
    struct Scripted {
        sent: Arc<Mutex<Vec<Command>>>,
        events: RefCell<VecDeque<Event>>,
    }

    impl Gateway for Scripted {
        fn send(&self, command: Command) {
            if let Ok(mut sent) = self.sent.lock() {
                sent.push(command);
            }
        }
        fn try_recv(&self) -> Option<Event> {
            self.events.borrow_mut().pop_front()
        }
    }

    #[test]
    fn commands_flow_out_and_events_flow_in() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let gateway = Scripted {
            sent: sent.clone(),
            events: RefCell::new(VecDeque::from([Event::Connections(Ok(Vec::new()))])),
        };
        let mut client = Client::new(Presenter::new(Vec::new(), Vec::new()), Box::new(gateway));
        // A new presenter asks for the saved connections.
        client.flush();
        assert!(matches!(
            sent.lock()
                .map(|s| s.first().map(|c| matches!(c, Command::LoadConnections))),
            Ok(Some(true))
        ));
        client.receive();
    }
}
