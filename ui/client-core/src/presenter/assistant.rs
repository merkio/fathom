//! The AI assistant panel: provider and model choice, asking, previewing and inserting SQL.

use super::*;

impl Presenter {
    pub fn show_ai_panel(&mut self) {
        self.right_panel = RightPanel::Ai;
    }

    /// Whether the connection runs in read-only mode.
    pub fn is_read_only(&self, connection: ConnectionId) -> bool {
        self.connections
            .iter()
            .find(|p| p.id == connection)
            .is_some_and(ConnectionProfile::read_only)
    }

    pub fn ai_select_provider(&mut self, id: ProviderId) {
        if self.ai.select_provider(id.clone()) {
            self.outbox.push(Command::ListModels(id.clone()));
            self.outbox.push(Command::LoadApiKeyStatus(id));
            self.outbox
                .push(Command::SaveAiSettings(self.ai.settings.clone()));
        }
    }

    pub fn ai_select_model(&mut self, id: ModelId) {
        self.ai.select_model(id);
        self.outbox
            .push(Command::SaveAiSettings(self.ai.settings.clone()));
    }

    pub fn ai_refresh_models(&mut self) {
        if let Some(provider) = self.ai.settings.provider.clone() {
            self.outbox.push(Command::ListModels(provider));
        }
    }

    /// Sends the typed API key to the secret store and forgets it.
    pub fn ai_save_key(&mut self) {
        let Some(provider) = self.ai.settings.provider.clone() else {
            return;
        };
        if self.ai.api_key_input.trim().is_empty() {
            return;
        }
        let key = secrecy::SecretString::from(
            std::mem::take(&mut self.ai.api_key_input).trim().to_owned(),
        );
        self.outbox.push(Command::SaveApiKey { provider, key });
    }

    pub fn ai_clear_key(&mut self) {
        if let Some(provider) = self.ai.settings.provider.clone() {
            self.outbox.push(Command::ClearApiKey(provider));
        }
    }

    /// Builds the request for the selected tab. Everything that would leave the machine is
    /// assembled here: the schema (metadata), the user's text, and result rows only if the user
    /// ticked the box for this request.
    pub(super) fn build_ask(&mut self, mode: AiMode) -> Result<AiAsk, String> {
        let (provider, model) = self.ai.ready()?;
        let id = self.selected.ok_or("Open a query tab first.")?;
        let tab = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .ok_or("Open a query tab first.")?;
        let open = self
            .open
            .iter()
            .find(|o| Some(o.session) == tab.session)
            .ok_or("The database of this tab is not open yet.")?;
        let driver = self
            .connections
            .iter()
            .find(|p| p.id == open.connection)
            .map(|p| p.driver_kind.clone())
            .ok_or("The connection of this tab is no longer in the list.")?;
        let Load::Ready(schema) = &open.schema else {
            return Err("The schema is still loading; try again in a moment.".into());
        };
        let editor = tab.text.trim();
        let input = self.ai.input.trim();

        let task = match mode {
            AiMode::Generate => {
                if input.is_empty() {
                    return Err("Describe the query you want first.".into());
                }
                AiTask::Generate {
                    question: input.to_owned(),
                    current_sql: (!editor.is_empty()).then(|| editor.to_owned()),
                }
            }
            AiMode::Explain | AiMode::Optimize => {
                if editor.is_empty() {
                    return Err("Write or paste some SQL in the editor first.".into());
                }
                if mode == AiMode::Explain {
                    AiTask::Explain {
                        sql: editor.to_owned(),
                    }
                } else {
                    AiTask::Optimize {
                        sql: editor.to_owned(),
                    }
                }
            }
            AiMode::Fix => {
                let TabState::Failed(error) = &tab.state else {
                    return Err("Nothing to fix: the last run of this tab did not fail.".into());
                };
                AiTask::Fix {
                    sql: tab.executed.clone(),
                    error: error.clone(),
                }
            }
            AiMode::Chat => {
                if input.is_empty() {
                    return Err("Type a message first.".into());
                }
                AiTask::Chat {
                    history: self.ai.chat.clone(),
                    question: input.to_owned(),
                }
            }
        };

        // Row data is shared only on explicit, per-request opt-in, and only a few rows.
        let sample_rows = match (&tab.state, self.ai.include_rows) {
            (TabState::Done(result), true) if !result.columns.is_empty() => {
                let mut sample = result.clone();
                sample.rows.truncate(MAX_SHARED_ROWS);
                Some(sample)
            }
            _ => None,
        };

        Ok(AiAsk {
            id: self.ai.next_id(),
            provider,
            model,
            driver,
            schema: schema.clone(),
            task,
            sample_rows,
        })
    }

    /// Starts an AI request. Nothing is executed: the reply only ever lands in the AI panel,
    /// and SQL reaches the editor when the user clicks "Insert".
    pub fn ai_ask(&mut self, mode: AiMode) {
        if self.ai.is_streaming() {
            return;
        }
        match self.build_ask(mode) {
            Ok(ask) => {
                let prompt = match &ask.task {
                    AiTask::Generate { question, .. } | AiTask::Chat { question, .. } => {
                        question.clone()
                    }
                    AiTask::Explain { .. } => "Explain the SQL in the editor".to_owned(),
                    AiTask::Optimize { .. } => "Optimize the SQL in the editor".to_owned(),
                    AiTask::Fix { .. } => "Fix the failed query".to_owned(),
                };
                self.ai.begin(AiRun {
                    id: ask.id,
                    mode,
                    prompt,
                    text: String::new(),
                    state: AiRunState::Streaming,
                });
                if mode.takes_input() {
                    self.ai.input.clear();
                }
                // Sharing rows never carries over to the next request.
                self.ai.include_rows = false;
                self.right_panel = RightPanel::Ai;
                self.outbox.push(Command::AiAsk(Box::new(ask)));
            }
            Err(message) => self.status = Some(Status::Error(message)),
        }
    }

    /// Asks for the exact prompt a request would send, without sending it.
    pub fn ai_preview(&mut self, mode: AiMode) {
        match self.build_ask(mode) {
            Ok(ask) => self.outbox.push(Command::AiPreview(Box::new(ask))),
            Err(message) => self.status = Some(Status::Error(message)),
        }
    }

    pub fn ai_stop(&mut self) {
        if let Some(AiRun {
            id,
            state: AiRunState::Streaming,
            ..
        }) = &self.ai.run
        {
            self.outbox.push(Command::AiStop(*id));
        }
    }

    /// One-click fix from a failed query.
    pub fn ai_fix_last_error(&mut self) {
        self.ai.mode = AiMode::Fix;
        self.ai_ask(AiMode::Fix);
    }

    /// Puts the reply's SQL into the selected editor tab. It is never run automatically.
    pub fn ai_insert_sql(&mut self, replace: bool) {
        let Some(AiRun {
            state: AiRunState::Done(reply),
            ..
        }) = &self.ai.run
        else {
            return;
        };
        let Some(sql) = reply.sql.clone() else { return };
        let Some(id) = self.selected else { return };
        if let Some(tab) = self.tab_mut(id) {
            if replace || tab.text.trim().is_empty() {
                tab.text = sql;
            } else {
                tab.text = format!("{}\n\n{sql}", tab.text.trim_end());
            }
            tab.completion = CompletionState::default();
        }
    }

    /// Closes the inline AI bar's reply (the reply is not kept).
    pub fn ai_dismiss(&mut self) {
        if !self.ai.is_streaming() {
            self.ai.run = None;
        }
    }

    /// Shows the History/AI panel on the AI tab (provider, model and key live there).
    pub fn open_ai_panel(&mut self) {
        self.right_panel = RightPanel::Ai;
        if !self.prefs.side_panel {
            self.toggle_side_panel();
        }
    }

    pub fn ai_current_settings(&self) -> &AiSettings {
        &self.ai.settings
    }
}
