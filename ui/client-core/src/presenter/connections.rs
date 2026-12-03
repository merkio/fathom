//! Connection manager: the add/edit form, connecting, schema refresh and the session lifecycle.

use super::*;

impl Presenter {
    pub fn new_connection_form(&mut self) {
        self.form = Some(ConnectionForm::new(self.dialects.first().map(|(k, _)| k)));
    }

    pub fn edit_connection(&mut self, id: ConnectionId) {
        if let Some(p) = self.connections.iter().find(|p| p.id == id) {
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

    pub fn delete_connection(&mut self, id: ConnectionId) {
        self.outbox.push(Command::DeleteConnection(id));
    }

    pub fn connect(&mut self, id: ConnectionId) {
        if self.connecting.insert(id) {
            self.outbox.push(Command::Connect(id));
        }
    }

    pub fn disconnect(&mut self, session: SessionId) {
        self.outbox.push(Command::Disconnect(session));
    }

    pub fn refresh_schema(&mut self, session: SessionId) {
        if let Some(open) = self.open.iter_mut().find(|o| o.session == session) {
            open.schema = Load::Loading;
            self.outbox.push(Command::LoadSchema(session));
        }
    }
}
