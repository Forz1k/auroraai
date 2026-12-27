//! Explicit owner-controlled local proposal transport; never accesses Runtime/model/session.
use aurora_core::sdk::loopback::{
    proposal::{
        valid_appearance_name, valid_transfer_text, valid_workflow_phrase, Event, PrivateDisplay,
        Received, Session, MAX_APPEARANCE_NAME_BYTES, MAX_APPEARANCE_NAME_UNITS,
        MAX_WORKFLOW_PHRASE_BYTES, MAX_WORKFLOW_PHRASE_UNITS,
    },
    Ticket,
};
use eframe::egui;

#[derive(Default)]
pub(super) struct Panel {
    session: Option<Session>,
    ready: Option<(u16, PrivateDisplay)>,
    ticket: Option<Ticket>,
    proposal: Option<Received>,
    status: &'static str,
    reply_mode: bool,
    appearance_mode: bool,
    appearance_status: &'static str,
    appearance_editor_live: bool,
    appearance_draft: String,
    appearance_offer: Option<String>,
    clear_appearance_editor: bool,
    workflow_mode: bool,
    workflow_status: &'static str,
    workflow_editor_live: bool,
    workflow_draft: String,
    workflow_offer: Option<String>,
    clear_workflow_editor: bool,
}
impl Panel {
    pub(super) fn cancel(&mut self) {
        let appearance = self.appearance_mode;
        let workflow = self.workflow_mode;
        let local_draft_only = (self.appearance_editor_live || self.workflow_editor_live)
            && self.session.is_none()
            && self.proposal.is_none();
        if appearance || self.appearance_editor_live {
            self.appearance_status = "Локальное предложение сценария закрыто.";
        }
        if workflow || self.workflow_editor_live {
            self.workflow_status = "Локальное предложение команды закрыто.";
        }
        self.workflow_mode = false;
        self.workflow_editor_live = false;
        self.workflow_offer = None;
        self.workflow_draft.clear();
        self.clear_workflow_editor = true;
        self.reply_mode = false;
        self.appearance_mode = false;
        self.appearance_editor_live = false;
        self.appearance_offer = None;
        self.appearance_draft.clear();
        self.clear_appearance_editor = true;
        self.session = None;
        self.ready = None;
        self.ticket = None;
        self.proposal = None;
        if !appearance && !workflow && !local_draft_only {
            self.status = "Локальный приём закрыт. Непринятое предложение удалено.";
        }
    }
    fn start(&mut self, ctx: &egui::Context, reply: Option<&str>) {
        self.cancel();
        let ctx = ctx.clone();
        let result = if let Some(text) = reply {
            Session::start_reply(text, move || ctx.request_repaint())
        } else {
            Session::start(move || ctx.request_repaint())
        };
        match result {
            Ok(session) => {
                self.session = Some(session);
                self.reply_mode = reply.is_some();
                self.status = if self.reply_mode {
                    "Открывается разовая передача ответа на 127.0.0.1…"
                } else {
                    "Открывается разовый приём на 127.0.0.1…"
                };
            }
            Err(_) => self.status = "Не удалось открыть локальный приём.",
        }
    }
    fn appearance_editor_id() -> egui::Id {
        egui::Id::new("nexora-appearance-name-v52")
    }

    pub(super) fn close_appearance(&mut self) {
        if self.appearance_mode {
            self.cancel();
        } else if self.appearance_editor_live || !self.appearance_draft.is_empty() {
            self.appearance_draft.clear();
            self.clear_appearance_editor = true;
            self.appearance_editor_live = false;
            self.appearance_status = "Черновик сценария очищен.";
        }
    }

    fn start_appearance(&mut self, ctx: &egui::Context) {
        if self.session.is_some()
            || self.proposal.is_some()
            || !valid_appearance_name(&self.appearance_draft)
        {
            return;
        }
        let name = std::mem::take(&mut self.appearance_draft);
        self.appearance_editor_live = false;
        self.clear_appearance_editor = true;
        self.appearance_mode = false;
        self.workflow_mode = false;
        self.appearance_offer = None;
        self.ready = None;
        self.ticket = None;
        let wake = ctx.clone();
        match Session::start_appearance(&name, move || wake.request_repaint()) {
            Ok(session) => {
                self.session = Some(session);
                self.appearance_mode = true;
                self.appearance_offer = Some(name);
                self.appearance_status =
                    "Открывается разовое предложение сценария NEXORA на 127.0.0.1…";
            }
            Err(_) => self.appearance_status = "Не удалось открыть локальное предложение сценария.",
        }
    }

    /// Call each desktop frame even when this panel is collapsed.
    pub(super) fn poll(
        &mut self,
        enabled: bool,
        reply_enabled: bool,
        named_enabled: bool,
        ctx: &egui::Context,
    ) {
        if self.clear_appearance_editor {
            ctx.data_mut(|d| {
                d.remove::<egui::text_edit::TextEditState>(Self::appearance_editor_id())
            });
            self.clear_appearance_editor = false;
        }
        if self.clear_workflow_editor {
            ctx.data_mut(|d| {
                d.remove::<egui::text_edit::TextEditState>(Self::workflow_editor_id())
            });
            self.clear_workflow_editor = false;
        }
        if !(if self.appearance_mode || self.workflow_mode {
            named_enabled
        } else if self.reply_mode {
            reply_enabled
        } else {
            enabled
        }) && (self.session.is_some() || self.proposal.is_some())
        {
            self.cancel();
            return;
        }
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.valid_for().is_zero())
            || self
                .proposal
                .as_ref()
                .is_some_and(|text| text.valid_for().is_zero())
        {
            let appearance = self.appearance_mode;
            let workflow = self.workflow_mode;
            self.cancel();
            if workflow {
                self.workflow_status = "Срок предложения команды истёк; повторов нет.";
            } else if appearance {
                self.appearance_status = "Срок предложения сценария истёк; повторов нет.";
            } else {
                self.status = "Срок локального предложения истёк; повторов нет.";
            }
            return;
        }
        while let Some(event) = self.session.as_ref().and_then(|s| s.poll()) {
            match event {
                Event::Ready(port, code) => {
                    self.ready = Some((port, code));
                    if self.workflow_mode {
                        self.workflow_status =
                            "Ожидается один локальный клиент. Не записывай и не пересылай код.";
                    } else if self.appearance_mode {
                        self.appearance_status =
                            "Ожидается один локальный клиент. Не записывай и не пересылай код.";
                    } else {
                        self.status =
                            "Ожидается один локальный клиент. Не записывай и не пересылай код.";
                    }
                }
                Event::Pending(ticket) => {
                    self.ready = None;
                    self.ticket = Some(ticket);
                    if self.workflow_mode {
                        self.workflow_status="Сверь номер. Разрешение только на предложение фразы, не на выполнение шагов.";
                    } else if self.appearance_mode {
                        self.appearance_status="Сверь номер. Разрешение только на предложение указанного сценария, не на применение.";
                    } else {
                        self.status="Сверь номер клиента. Разрешение только на передачу текста, не на модель.";
                    }
                }
                Event::Received(text) => {
                    self.session = None;
                    self.ready = None;
                    self.ticket = None;
                    if text.valid_for().is_zero() {
                        self.status = "Срок локального предложения истёк; повторов нет.";
                    } else {
                        self.proposal = Some(text);
                        self.status = "Текст получен локально. Ничего не отправлялось в ChatGPT.";
                    }
                }
                Event::Sent => {
                    self.session = None;
                    self.ready = None;
                    self.ticket = None;
                    self.appearance_offer = None;
                    self.workflow_offer = None;
                    if self.workflow_mode {
                        self.workflow_status="NEXORA подтвердила приём одной локальной фразы. Это не совпадение, просмотр шагов или выполнение.";
                    } else if self.appearance_mode {
                        self.appearance_status="NEXORA подтвердила локальный приём предложения. Это не поиск, предпросмотр или применение настроек.";
                    } else {
                        self.status="NEXORA подтвердила приём одного локального текста. Это не выполнение действий.";
                    }
                }
                Event::Closed => {
                    let appearance = self.appearance_mode;
                    let workflow = self.workflow_mode;
                    self.cancel();
                    if workflow {
                        self.workflow_status =
                            "Предложение команды недоступно, отозвано или завершилось по времени.";
                    } else if appearance {
                        self.appearance_status="Локальное предложение недоступно, отозвано или завершилось по времени.";
                    } else {
                        self.status =
                            "Локальный сеанс недоступен, отозван или завершился по времени.";
                    }
                }
            }
        }
        // Schedule expiry even when the owner collapses the controls.
        if let Some(s) = &self.session {
            ctx.request_repaint_after(s.valid_for());
        }
        if let Some(text) = &self.proposal {
            ctx.request_repaint_after(text.valid_for());
        }
    }
    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        enabled: bool,
        draft_empty: bool,
        completed: Option<&str>,
    ) -> Option<String> {
        let reply = completed.filter(|s| valid_transfer_text(s));
        // Appearance has its own local UI; never expose or accept that ticket in ChatGPT.
        if (self.appearance_mode || self.workflow_mode) && self.session.is_some() {
            ui.weak("Сначала заверши локальное предложение сценария в NEXORA.");
            return None;
        }
        self.poll(enabled, reply.is_some(), false, ui.ctx());
        ui.weak("NEXORA · разовое локальное предложение. Отключено по умолчанию. Сначала разреши один локальный текст, затем отдельно проверь точный запрос и модель. Ответ передаётся только отдельным явно разрешённым сеансом. Аккаунт, голос, память и действия не передаются.");
        if ui
            .add_enabled(
                enabled && draft_empty && self.session.is_none() && self.proposal.is_none(),
                egui::Button::new("Открыть локальный приём на 90 с"),
            )
            .clicked()
        {
            self.start(ui.ctx(), None);
        }
        if completed.is_some() && reply.is_none() {
            ui.weak("Завершённый ответ не подходит для передачи (до 2048 байт UTF-8, без управляющих символов).");
        }
        if ui
            .add_enabled(
                reply.is_some() && self.session.is_none() && self.proposal.is_none(),
                egui::Button::new("Поделиться этим завершённым ответом с NEXORA на 90 с"),
            )
            .clicked()
        {
            if let Some(text) = reply {
                self.start(ui.ctx(), Some(text));
            }
        }
        if let Some((port, code)) = &self.ready {
            ui.label(format!("Порт: {port} (только этот компьютер)"));
            ui.label(egui::RichText::new(code.text()).monospace());
            ui.weak(
                "Введи одноразовый код в приватном окне NEXORA. Не сохраняй и не записывай экран.",
            );
        }
        if self.reply_mode && self.session.is_some() {
            if let Some(text) = reply {
                ui.label("Точный ранее завершённый текст для передачи:");
                egui::ScrollArea::vertical()
                    .id_salt("aurora-reply-approved-preview")
                    .max_height(140.)
                    .show(ui, |ui| {
                        ui.label(text);
                    });
                ui.weak("После отправки полученные данные нельзя отозвать. Никакой новый запрос не выполняется.");
            }
        }
        if let Some(ticket) = self.ticket {
            ui.label(format!("Номер для сверки: {}", ticket.label()));
            if ui
                .button(if self.reply_mode {
                    "Номер совпадает — передать показанный ответ"
                } else {
                    "Номер совпадает — принять один текст"
                })
                .clicked()
            {
                let accepted = self.session.as_mut().is_some_and(|s| s.allow(ticket));
                self.ticket = None;
                if accepted {
                    self.status = "Разрешён только один локальный текст.";
                } else {
                    self.cancel();
                }
            }
        }
        if (self.session.is_some() || self.proposal.is_some())
            && ui.button("Отозвать / закрыть локальный сеанс").clicked()
        {
            self.cancel();
        }
        if let Some(text) = self.proposal.as_ref().and_then(Received::text) {
            ui.label("Полученный текст (не выполнен):");
            egui::ScrollArea::vertical()
                .id_salt("aurora-local-proposal-preview")
                .max_height(130.)
                .show(ui, |ui| {
                    ui.label(text);
                });
            if !draft_empty {
                ui.weak("Сначала очисти текущий черновик разового запроса.");
            }
            if ui
                .add_enabled(
                    enabled && draft_empty,
                    egui::Button::new("Перенести в разовый запрос для проверки"),
                )
                .clicked()
            {
                let draft = self
                    .proposal
                    .take()
                    .and_then(|text| text.text().map(str::to_owned));
                self.status = if draft.is_some() {
                    "Передано в локальный черновик. Требуется отдельное разрешение ChatGPT."
                } else {
                    "Срок локального предложения истёк; повторов нет."
                };
                return draft;
            }
        }
        if let Some(s) = &self.session {
            ui.ctx().request_repaint_after(s.valid_for());
        }
        if !self.status.is_empty() {
            ui.label(self.status);
        }
        None
    }

    /// Separate typed owner panel, no copied model/voice draft or automatic transfer.
    fn workflow_editor_id() -> egui::Id {
        egui::Id::new("nexora-workflow-phrase-v62")
    }

    pub(super) fn close_workflow(&mut self) {
        if self.workflow_mode {
            self.cancel();
        } else if self.workflow_editor_live || !self.workflow_draft.is_empty() {
            self.workflow_draft.clear();
            self.clear_workflow_editor = true;
            self.workflow_editor_live = false;
            self.workflow_status = "Черновик команды очищен.";
        }
    }

    fn start_workflow(&mut self, ctx: &egui::Context) {
        if self.session.is_some()
            || self.proposal.is_some()
            || !valid_workflow_phrase(&self.workflow_draft)
        {
            return;
        }
        let phrase = std::mem::take(&mut self.workflow_draft);
        self.workflow_editor_live = false;
        self.clear_workflow_editor = true;
        self.workflow_mode = false;
        self.appearance_mode = false;
        self.reply_mode = false;
        self.workflow_offer = None;
        self.ready = None;
        self.ticket = None;
        let wake = ctx.clone();
        match Session::start_workflow(&phrase, move || wake.request_repaint()) {
            Ok(session) => {
                self.session = Some(session);
                self.workflow_mode = true;
                self.workflow_offer = Some(phrase);
                self.workflow_status =
                    "Открывается разовое предложение локальной команды на 127.0.0.1…";
            }
            Err(_) => self.workflow_status = "Не удалось открыть локальное предложение команды.",
        }
    }

    pub(super) fn workflow_ui(
        &mut self,
        ui: &mut egui::Ui,
        scope: bool,
        start_enabled: bool,
    ) -> AppearanceUi {
        let mut probe = AppearanceUi::default();
        if !scope {
            self.close_workflow();
        }
        ui.weak("Только точная фраза сохранённого сценария NEXORA. Никаких запросов модели, голосовых команд или автоматического выполнения.");
        let idle = self.session.is_none() && self.proposal.is_none();
        if !idle && !self.workflow_mode {
            ui.weak("Другой локальный сеанс активен. Заверши его прежде, чем передать команду.");
            return probe;
        }
        if idle {
            self.workflow_editor_live = scope;
            ui.label("Введи точную фразу сохранённого локального сценария:");
            let editor = ui.add_enabled(
                scope,
                egui::TextEdit::singleline(&mut self.workflow_draft)
                    .id(Self::workflow_editor_id())
                    .char_limit(MAX_WORKFLOW_PHRASE_UNITS)
                    .hint_text("Например, Моё утро"),
            );
            probe.editor = Some(editor.rect);
            ui.weak(format!(
                "{} / {} байт UTF-8, {} / {} единиц UTF-16. Микрофон должен быть выключен.",
                self.workflow_draft.len(),
                MAX_WORKFLOW_PHRASE_BYTES,
                self.workflow_draft.encode_utf16().count(),
                MAX_WORKFLOW_PHRASE_UNITS
            ));
            let response = ui.add_enabled(
                scope && start_enabled && valid_workflow_phrase(&self.workflow_draft),
                egui::Button::new("Предложить локальную команду на 90 с"),
            );
            probe.start = Some(response.rect);
            if response.clicked() {
                self.start_workflow(ui.ctx());
            }
        }
        if self.workflow_mode && self.session.is_some() {
            if let Some(phrase) = &self.workflow_offer {
                ui.label("Точная фраза (не разрешает выполнение):");
                ui.label(phrase);
            }
            if let Some((port, code)) = &self.ready {
                ui.label(format!("Порт: {port} (только этот компьютер)"));
                ui.label(egui::RichText::new(code.text()).monospace());
                ui.weak("Введи одноразовый код в приватном окне NEXORA. Не сохраняй и не записывай экран.");
            }
            if let Some(ticket) = self.ticket {
                ui.label(format!("Номер для сверки: {}", ticket.label()));
                let response = ui.add_enabled(
                    scope && start_enabled,
                    egui::Button::new("Номер совпадает — передать только фразу"),
                );
                probe.allow = Some(response.rect);
                if response.clicked() {
                    let accepted = self.session.as_mut().is_some_and(|s| s.allow(ticket));
                    self.ticket = None;
                    if accepted {
                        self.workflow_status =
                            "Разрешена ровно одна фраза. Выполнение не разрешено.";
                    } else {
                        self.cancel();
                    }
                }
            }
            ui.weak("Переданные данные нельзя отозвать. В Studio отдельно проверь все шаги и подтверди запуск, если хочешь выполнить сценарий.");
            let response = ui.button("Отозвать / закрыть предложение команды");
            probe.cancel = Some(response.rect);
            if response.clicked() {
                self.cancel();
            }
        } else if idle && !self.workflow_draft.is_empty() && ui.button("Очистить фразу").clicked()
        {
            self.close_workflow();
        }
        if !self.workflow_status.is_empty() {
            ui.label(self.workflow_status);
        }
        probe
    }

    /// Separate account-free owner panel, using the same single Session and grant.
    /// A preview-mode speech draft can only ever be copied by this explicit button.
    pub(super) fn appearance_ui(
        &mut self,
        ui: &mut egui::Ui,
        scope: bool,
        start_enabled: bool,
        local_draft: Option<&str>,
    ) -> AppearanceUi {
        let mut probe = AppearanceUi::default();
        if !scope {
            self.close_appearance();
        }
        ui.weak("Один сохранённый сценарий оформления NEXORA. Никаких запросов модели, действий Windows или автоматического применения.");
        let idle = self.session.is_none() && self.proposal.is_none();
        if let Some(copy) = local_draft.filter(|name| valid_appearance_name(name)) {
            let response = ui.add_enabled(
                scope && idle,
                egui::Button::new("Использовать локальный черновик речи"),
            );
            probe.copy = Some(response.rect);
            if response.clicked() {
                self.appearance_draft = copy.to_owned();
                ui.ctx().data_mut(|d| {
                    d.remove::<egui::text_edit::TextEditState>(Self::appearance_editor_id())
                });
                self.clear_appearance_editor = false;
            }
        }
        if !idle && !self.appearance_mode {
            ui.weak("Другой локальный сеанс активен. Заверши его прежде, чем передать сценарий.");
            return probe;
        }
        if idle {
            self.appearance_editor_live = scope;
            ui.label("Точное название сохранённого сценария:");
            ui.add_enabled(
                scope,
                egui::TextEdit::singleline(&mut self.appearance_draft)
                    .id(Self::appearance_editor_id())
                    .char_limit(MAX_APPEARANCE_NAME_UNITS)
                    .hint_text("Например, Ночь"),
            );
            ui.weak(format!("{} / {} байт UTF-8. Если использовал черновик речи, выключи микрофон перед передачей.", self.appearance_draft.len(), MAX_APPEARANCE_NAME_BYTES));
            let response = ui.add_enabled(
                scope && start_enabled && valid_appearance_name(&self.appearance_draft),
                egui::Button::new("Предложить сценарий NEXORA на 90 с"),
            );
            probe.start = Some(response.rect);
            if response.clicked() {
                self.start_appearance(ui.ctx());
            }
        }
        if self.appearance_mode && self.session.is_some() {
            if let Some(name) = &self.appearance_offer {
                ui.label("Точный предлагаемый сценарий (не будет применён автоматически):");
                ui.label(name);
            }
            if let Some((port, code)) = &self.ready {
                ui.label(format!("Порт: {port} (только этот компьютер)"));
                ui.label(egui::RichText::new(code.text()).monospace());
                ui.weak("Введи одноразовый код в приватном окне NEXORA. Не сохраняй и не записывай экран.");
            }
            if let Some(ticket) = self.ticket {
                ui.label(format!("Номер для сверки: {}", ticket.label()));
                let response = ui.add_enabled(
                    scope && start_enabled,
                    egui::Button::new("Номер совпадает — передать предложение"),
                );
                probe.allow = Some(response.rect);
                if response.clicked() {
                    let accepted = self.session.as_mut().is_some_and(|s| s.allow(ticket));
                    self.ticket = None;
                    if accepted {
                        self.appearance_status =
                            "Разрешено ровно одно предложение сценария. Применение запрещено.";
                    } else {
                        self.cancel();
                    }
                }
            }
            ui.weak("После передачи данные нельзя отозвать. В NEXORA отдельно открой предпросмотр и реши, применять ли его.");
            let response = ui.button("Отозвать / закрыть предложение сценария");
            probe.cancel = Some(response.rect);
            if response.clicked() {
                self.cancel();
            }
        } else if idle
            && !self.appearance_draft.is_empty()
            && ui.button("Очистить название").clicked()
        {
            self.close_appearance();
        }
        if !self.appearance_status.is_empty() {
            ui.label(self.appearance_status);
        }
        probe
    }
}

/// Concrete response geometry used by deterministic owned egui input QA (not a command API).
#[derive(Default)]
pub(super) struct AppearanceUi {
    pub(super) editor: Option<egui::Rect>,
    pub(super) copy: Option<egui::Rect>,
    pub(super) start: Option<egui::Rect>,
    pub(super) allow: Option<egui::Rect>,
    pub(super) cancel: Option<egui::Rect>,
}

#[cfg(test)]
#[path = "proposal/appearance_tests.rs"]
mod appearance_tests;

#[cfg(windows)]
#[path = "proposal/appearance_render.rs"]
mod appearance_render;
#[cfg(windows)]
pub(super) use appearance_render::hosted_appearance_render;

#[cfg(test)]
#[path = "proposal/workflow_tests.rs"]
mod workflow_tests;
