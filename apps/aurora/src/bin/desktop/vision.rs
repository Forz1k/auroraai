use aurora_vision::{Error, Lang};
use eframe::egui;
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
};
use windows_sys::Win32::UI::Controls::Dialogs::*;
fn choose_png() -> Option<PathBuf> {
    let mut buffer = vec![0u16; 32768];
    let filter: Vec<_> = "PNG (*.png)\0*.png\0\0".encode_utf16().collect();
    let title: Vec<_> = "Выберите своё изображение PNG для одного локального распознавания\0"
        .encode_utf16()
        .collect();
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: filter.as_ptr(),
        lpstrTitle: title.as_ptr(),
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_HIDEREADONLY,
        ..Default::default()
    };
    // SAFETY: all buffers are live, UTF-16 terminated and correctly sized.
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        return None;
    }
    let n = buffer.iter().position(|v| *v == 0)?;
    Some(PathBuf::from(OsString::from_wide(&buffer[..n])))
}
struct Active {
    rx: mpsc::Receiver<Result<String, Error>>,
    cancel: Arc<AtomicBool>,
}
impl Drop for Active {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release)
    }
}
pub struct Vision {
    lang: Lang,
    active: Option<Active>,
    output: String,
}
impl Default for Vision {
    fn default() -> Self {
        Self {
            lang: Lang::Rus,
            active: None,
            output: String::new(),
        }
    }
}
impl Vision {
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        ui.label("Только выбранный вами PNG. Экран и окна не считываются. Текст не озвучивается, не сохраняется и не передаётся моделям.");
        let ready = self.active.as_ref().and_then(|a| match a.rx.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(Error::Failed)),
            Err(mpsc::TryRecvError::Empty) => None,
        });
        if let Some(result) = ready {
            self.active = None;
            self.output = match result {
                Ok(s) if s.is_empty() => "Текст не обнаружен.".into(),
                Ok(s) => s,
                Err(e) => e.message().into(),
            };
        }
        if let Some(a) = &self.active {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Идёт локальное распознавание…");
                if ui.button("Отменить").clicked() {
                    a.cancel.store(true, Ordering::Release)
                }
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.lang, Lang::Rus, "Русский");
                ui.selectable_value(&mut self.lang, Lang::Eng, "English");
                if ui.button("Выбрать PNG и распознать").clicked() {
                    if let Some(path) = choose_png() {
                        self.output.clear();
                        let lang = self.lang;
                        let (cancel, ctx) = (Arc::new(AtomicBool::new(false)), ui.ctx().clone());
                        let (tx, rx) = mpsc::channel();
                        let stop = cancel.clone();
                        std::thread::spawn(move || {
                            let _ = tx.send(aurora_vision::file(&path, lang, &stop));
                            ctx.request_repaint();
                        });
                        self.active = Some(Active { rx, cancel });
                    }
                }
            });
        }
        if !self.output.is_empty() {
            ui.horizontal(|ui| {
                if ui.button("Скопировать текст").clicked() {
                    ui.ctx().copy_text(self.output.clone())
                }
                if ui.button("Очистить результат").clicked() {
                    self.output.clear()
                }
            });
            egui::ScrollArea::vertical()
                .id_salt("local-ocr-text")
                .max_height(120.0)
                .show(ui, |ui| {
                    ui.label(&self.output);
                });
        }
    }
}
