//! Explicit local actions. A model's answer cannot create a preview object.
use aurora_core::local::actions::Preview;
use eframe::egui;

pub(super) enum Intent {
    Stop,
    Submit(String),
}
pub(super) struct Editor {
    pub open: bool,
    pub preview: Option<Preview>,
    pub output: String,
    draft: String,
}
impl Default for Editor {
    fn default() -> Self {
        Self {
            open: false,
            preview: None,
            output: String::new(),
            draft: "дата; система".into(),
        }
    }
}
impl Editor {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        busy: bool,
        action_active: bool,
    ) -> Option<Intent> {
        if ui.button("Локальные действия…").clicked() {
            self.open = true;
        }
        let mut chosen = None;
        egui::Window::new("Локальные действия").open(&mut self.open).default_width(430.0).vscroll(true).show(ui.ctx(),|ui|{
            ui.label("Только на этом устройстве. План можно проверить до запуска. Модель и голос не могут его подтвердить.");
            if self.preview.as_ref().is_some_and(|p| p.valid_for().is_zero()) {
                self.preview=None;
                self.output="Время подтверждения истекло. Подготовь новый план.".into();
            }
            if let Some(p)=&self.preview {
                ui.heading("Проверь шаги");
                ui.label(p.scope());
                ui.horizontal_wrapped(|ui|{
                    if ui.add_enabled(!busy, egui::Button::new("Подтверждаю этот план")).clicked(){
                        chosen=Some(Intent::Submit(p.run_command()));
                    }
                    if ui.add_enabled(!busy,egui::Button::new("Отозвать план")).clicked(){
                        chosen=Some(Intent::Submit(p.cancel_command()));
                    }
                });
            } else {
                ui.horizontal_wrapped(|ui|{
                    for (title,value) in [("Проверить систему","дата; система; нагрузка"),("Сводка процессов","сводка процессов"),("Блокнот","запусти блокнот"),("Калькулятор","запусти калькулятор"),("Начать 25 минут работы","нагрузка; таймер на 25 минут")] {
                        if ui.add_enabled(!busy,egui::Button::new(title)).clicked(){self.draft=value.into();}
                    }
                });
                ui.label("До шести шагов через «;». Таймер или запуск программы допустим только один, последним шагом.");
                ui.add_enabled(!busy,egui::TextEdit::singleline(&mut self.draft).char_limit(192));
                if ui.add_enabled(!busy && !self.draft.trim().is_empty(),egui::Button::new("Предпросмотр без выполнения")).clicked() {
                    chosen=Some(Intent::Submit(format!("/actions preview {}",self.draft.trim())));
                }
            }
            if action_active && ui.button("Остановить выполнение").clicked(){chosen=Some(Intent::Stop);}
            if ui.add_enabled(!busy,egui::Button::new("Журнал действий")).clicked(){chosen=Some(Intent::Submit("/actions journal".into()));}
            if !self.output.is_empty() && !(self.preview.is_some() && self.output.starts_with("Предпросмотр")) {
                ui.separator();
                egui::ScrollArea::vertical().id_salt("actions-log").max_height(180.0).show(ui,|ui|{
                    for line in self.output.lines().filter(|s| !s.starts_with("/actions run ") && !s.starts_with("/actions cancel ")){
                        ui.label(line);
                    }
                });
            }
        });
        chosen
    }
}
