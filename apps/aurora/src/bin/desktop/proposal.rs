//! Explicit owner-controlled local proposal transport; never accesses Runtime/model/session.
use aurora_core::sdk::loopback::{
    proposal::{Event, PrivateDisplay, Received, Session},
    Ticket,
};

#[derive(Default)]
pub(super) struct Panel {
    session: Option<Session>,
    ready: Option<(u16, PrivateDisplay)>,
    ticket: Option<Ticket>,
    proposal: Option<Received>,
    status: &'static str,
}
impl Panel {
    pub(super) fn cancel(&mut self) {
        self.session = None;
        self.ready = None;
        self.ticket = None;
        self.proposal = None;
        self.status = "Локальный приём закрыт. Непринятое предложение удалено.";
    }
    fn start(&mut self, ctx: &egui::Context) {
        self.cancel();
        let ctx = ctx.clone();
        match Session::start(move || ctx.request_repaint()) {
            Ok(session) => {
                self.session = Some(session);
                self.status = "Открывается разовый приём на 127.0.0.1…";
            }
            Err(_) => self.status = "Не удалось открыть локальный приём.",
        }
    }
    /// Call each desktop frame even when this panel is collapsed.
    pub(super) fn poll(&mut self, enabled: bool, ctx: &egui::Context) {
        if !enabled && (self.session.is_some() || self.proposal.is_some()) {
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
            self.cancel();
            self.status = "Срок локального предложения истёк; повторов нет.";
            return;
        }
        while let Some(event) = self.session.as_ref().and_then(|s| s.poll()) {
            match event {
                Event::Ready(port, code) => {
                    self.ready = Some((port, code));
                    self.status =
                        "Ожидается один локальный клиент. Не записывай и не пересылай код.";
                }
                Event::Pending(ticket) => {
                    self.ready = None;
                    self.ticket = Some(ticket);
                    self.status =
                        "Сверь номер клиента. Разрешение только на передачу текста, не на модель.";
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
                Event::Closed => {
                    self.cancel();
                    self.status = "Локальный сеанс недоступен, отозван или завершился по времени.";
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
    ) -> Option<String> {
        self.poll(enabled, ui.ctx());
        ui.weak("NEXORA · разовое локальное предложение. Отключено по умолчанию. Сначала разреши один локальный текст, затем отдельно проверь точный запрос и модель. Ответ, аккаунт, голос, память и действия не передаются клиенту.");
        if ui
            .add_enabled(
                enabled && draft_empty && self.session.is_none() && self.proposal.is_none(),
                egui::Button::new("Открыть локальный приём на 90 с"),
            )
            .clicked()
        {
            self.start(ui.ctx());
        }
        if let Some((port, code)) = &self.ready {
            ui.label(format!("Порт: {port} (только этот компьютер)"));
            ui.label(egui::RichText::new(code.text()).monospace());
            ui.weak(
                "Введи одноразовый код в приватном окне NEXORA. Не сохраняй и не записывай экран.",
            );
        }
        if let Some(ticket) = self.ticket {
            ui.label(format!("Номер для сверки: {}", ticket.label()));
            if ui.button("Номер совпадает — принять один текст").clicked()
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
        if self.session.is_some() || self.proposal.is_some() {
            if ui.button("Отозвать / закрыть локальный приём").clicked()
            {
                self.cancel();
            }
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
}
