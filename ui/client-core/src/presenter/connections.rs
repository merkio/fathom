//! Connection manager: the add/edit form, connecting, schema refresh and the session lifecycle.

use super::*;

impl Presenter {
    pub fn new_connection_form(&mut self) {
        self.form = Some(ConnectionForm::new(self.dialects.first().map(|(k, _)| k)));
    }

    pub fn edit_connection(&mut self, id: ConnectionId) {
        if let Some(p) = self
            .connections
            .iter()
            .find(|p| p.id == id && !p.declared())
        {
            self.form = Some(ConnectionForm::from_profile(p));
        }
    }

    pub fn cancel_form(&mut self) {
        self.form = None;
    }

    pub fn save_form(&mut self) {
        let Some(form) = self.form.as_mut() else {
            return;
        };
        match form.to_profile() {
            Ok(profile) => {
                let password = form.take_password();
                self.outbox
                    .push(Command::SaveConnection { profile, password });
            }
            Err(e) => self.status = Some(Status::Error(e)),
        }
    }

    /// "Connect & choose databases": saves the form, connects, then opens the instances dialog
    /// so the user picks what the explorer shows (nothing is added to it automatically).
    pub fn save_form_and_choose(&mut self) {
        self.connect_after_save = true;
        self.save_form();
        // An invalid form sends nothing; do not leave the flag armed for a later save.
        if !self
            .outbox
            .iter()
            .any(|c| matches!(c, Command::SaveConnection { .. }))
        {
            self.connect_after_save = false;
        }
    }

    pub fn test_form(&mut self) {
        let Some(form) = self.form.as_mut() else {
            return;
        };
        match form.to_profile() {
            Ok(profile) => {
                // Testing keeps the typed password in the form so it can still be saved.
                let password = (!form.password.is_empty())
                    .then(|| secrecy::SecretString::from(form.password.clone()));
                self.testing = true;
                self.outbox
                    .push(Command::TestConnection { profile, password });
            }
            Err(e) => self.status = Some(Status::Error(e)),
        }
    }

    /// Whether a connection may be deleted: one in the list that the configuration file does
    /// not declare.
    fn deletable(&self, id: ConnectionId) -> bool {
        self.connections.iter().any(|p| p.id == id && !p.declared())
    }

    /// "Delete" on a connection: asks first; nothing is deleted yet.
    pub fn request_delete_connection(&mut self, id: ConnectionId) {
        if self.deletable(id) {
            self.deleting_connection = Some(id);
        }
    }

    pub fn cancel_delete_connection(&mut self) {
        self.deleting_connection = None;
    }

    /// The user confirmed the question.
    pub fn confirm_delete_connection(&mut self) {
        if let Some(id) = self.deleting_connection.take()
            && self.deletable(id)
        {
            self.outbox.push(Command::DeleteConnection(id));
        }
    }

    pub fn connect(&mut self, id: ConnectionId) {
        if self.connecting.insert(id) {
            self.outbox.push(Command::Connect(id));
        }
    }

    /// Disconnects the connection a session belongs to: all its sessions.
    pub fn disconnect(&mut self, session: SessionId) {
        let Some(connection) = self
            .open
            .iter()
            .find(|o| o.session == session)
            .map(|o| o.connection)
        else {
            return;
        };
        // Whatever changed since the last save, then never again for this opening.
        self.flush_tabs_of(connection);
        self.closing.insert(connection);
        self.opening.retain(|(c, _)| *c != connection);
        let sessions = self.open.iter().filter(|o| o.connection == connection);
        self.outbox
            .extend(sessions.map(|o| Command::Disconnect(o.session)));
    }

    /// Reloads everything the explorer shows of a connection.
    pub fn refresh_connection(&mut self, connection: ConnectionId) {
        let shared = self.model_of(connection) == DatabaseModel::Shared;
        let sessions: Vec<SessionId> = self
            .open
            .iter()
            .filter(|o| o.connection == connection)
            .map(|o| o.session)
            .collect();
        // One session reloads them all on a shared engine.
        let reload = if shared { 1 } else { sessions.len() };
        for session in sessions.iter().take(reload) {
            self.refresh_schema(*session);
        }
        if self.model_of(connection) != DatabaseModel::Single
            && let Some(session) = sessions.first()
        {
            self.load_databases(*session);
        }
    }

    /// Reloads a session's schema. On a shared engine every session reads the same databases,
    /// so all of the connection's are reloaded.
    pub fn refresh_schema(&mut self, session: SessionId) {
        let Some(open) = self.open.iter().find(|o| o.session == session) else {
            return;
        };
        let (connection, shared) = (
            open.connection,
            open.dialect.databases == DatabaseModel::Shared,
        );
        for open in &mut self.open {
            if open.session == session || (shared && open.connection == connection) {
                open.schema = Load::Loading;
                self.outbox.push(Command::LoadSchema(open.session));
            }
        }
    }
}
