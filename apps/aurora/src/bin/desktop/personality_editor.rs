//! Edits three bounded response-style controls in the local profile, not a prompt or provider.
use aurora_core::personality::{self, Address, Personality, Tone};
use eframe::egui;

pub(super) struct Editor {
    initial: Option<Personality>,
    draft: Personality,
    notice: String,
    confirm_reset: bool,
}
impl Editor {
    pub fn open() -> Self {
        let saved = personality::load().ok();
        Self {
            initial: saved,
            draft: saved.unwrap_or_default(),
            notice: if saved.is_none() {
                "Не удалось прочитать стиль. До исправления запросы к моделям не выполняются."
                    .into()
            } else {
                String::new()
            },
            confirm_reset: false,
        }
    }
    pub fn ui(&mut self, ctx: &egui::Context) -> bool {
        let mut keep = true;
        egui::Window::new("Стиль ответа").collapsible(false).resizable(true).default_width(430.).show(ctx,|ui|{
            ui.label("Только оформление будущих ответов моделей. Микрофон, сеть, доступ к аккаунту и права на действия не меняются.");
            ui.add_enabled_ui(self.initial.is_some(),|ui|{
                ui.strong("Тон и подробность");
                ui.horizontal_wrapped(|ui|{for tone in Tone::ALL {ui.selectable_value(&mut self.draft.tone,tone,tone.label());}});
                ui.weak(self.draft.tone.hint());
                ui.strong("Обращение");
                ui.horizontal_wrapped(|ui|{for a in Address::ALL {ui.selectable_value(&mut self.draft.address,a,a.label());}});
                ui.checkbox(&mut self.draft.optional_tip,"Предлагать один уместный следующий шаг");
            });
            ui.separator();
            ui.small("В инструкцию о стиле не входят имя, заметки и история. Прежние правила контекста не меняются. Модель может следовать стилю не всегда.");
            if !self.notice.is_empty(){ui.label(&self.notice);}
            if self.confirm_reset {
                ui.label("Сбросить только стиль ответа? Рабочие данные и настройки присутствия останутся прежними.");
                ui.horizontal_wrapped(|ui|{
                    if ui.button("Да, сбросить стиль").clicked(){
                        match personality::apply(self.initial,None){
                            Ok(())=>keep=false,
                            Err(e)=>self.notice=e.to_string(),
                        }
                        self.confirm_reset=false;
                    }
                    if ui.button("Оставить").clicked(){self.confirm_reset=false;}
                });
            } else {
                ui.horizontal_wrapped(|ui|{
                    if ui.add_enabled(self.initial.is_some(),egui::Button::new("Сохранить")).clicked(){
                        match personality::apply(self.initial,Some(self.draft)){
                            Ok(())=>keep=false,
                            Err(e)=>self.notice=e.to_string(),
                        }
                    }
                    if ui.button("Сбросить…").clicked(){self.confirm_reset=true;}
                    if ui.button("Закрыть без сохранения").clicked(){keep=false;}
                });
            }
        });
        keep
    }
}
