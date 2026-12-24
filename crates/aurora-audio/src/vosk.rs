use super::Result;
use libloading::Library;
use std::{
    ffi::{c_char, c_void, CStr, CString},
    path::Path,
};

type Handle = *mut c_void;
type Free = unsafe extern "C" fn(Handle);
type Read = unsafe extern "C" fn(Handle) -> *const c_char;
type Feed = unsafe extern "C" fn(Handle, *const i16, i32) -> i32;

pub struct Engine {
    rec: Handle,
    model: Handle,
    reset: Free,
    grammar: Handle,
    free_rec: Free,
    free_model: Free,
    feed: Feed,
    partial: Read,
    result: Read,
    finish: Read,
    _lib: Library,
}

impl Engine {
    // Requires a trusted Vosk 0.3.45 library and dependencies. Keep all handles private,
    // copy returned strings before subsequent calls and free objects before unload.
    pub unsafe fn open(dll: &Path, path: &Path) -> Result<Self> {
        if !path.join("am/final.mdl").is_file() {
            return Err("Нет am/final.mdl".into());
        }
        let path = CString::new(path.to_str().ok_or("Недопустимый путь модели")?)?;
        #[cfg(windows)]
        // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32
        let lib: Library =
            libloading::os::windows::Library::load_with_flags(dll.canonicalize()?, 0x900)?.into();
        #[cfg(not(windows))]
        let lib = Library::new(dll.canonicalize()?)?;
        let new_model =
            *lib.get::<unsafe extern "C" fn(*const c_char) -> Handle>(b"vosk_model_new")?;
        let new_rec =
            *lib.get::<unsafe extern "C" fn(Handle, f32) -> Handle>(b"vosk_recognizer_new")?;
        let words = *lib.get::<unsafe extern "C" fn(Handle, i32)>(b"vosk_recognizer_set_words")?;
        let free_model: Free = *lib.get(b"vosk_model_free")?;
        let free_rec: Free = *lib.get(b"vosk_recognizer_free")?;
        let feed = *lib.get(b"vosk_recognizer_accept_waveform_s")?;
        let partial = *lib.get(b"vosk_recognizer_partial_result")?;
        let result = *lib.get(b"vosk_recognizer_result")?;
        let finish = *lib.get(b"vosk_recognizer_final_result")?;
        let reset = *lib.get(b"vosk_recognizer_reset")?;
        let new_grammar = *lib.get::<unsafe extern "C" fn(Handle, f32, *const c_char) -> Handle>(
            b"vosk_recognizer_new_grm",
        )?;
        let model = new_model(path.as_ptr());
        if model.is_null() {
            return Err("Ошибка загрузки модели".into());
        }
        let rec = new_rec(model, 16000.);
        if rec.is_null() {
            free_model(model);
            return Err("Ошибка инициализации Vosk".into());
        }
        words(rec, 1);
        let list = CString::new(r#"["аврора", "[unk]"]"#)?;
        let grammar = new_grammar(model, 16000., list.as_ptr());
        if grammar.is_null() {
            free_rec(rec);
            free_model(model);
            return Err("Сбой грамматики".into());
        }
        words(grammar, 1);
        Ok(Self {
            rec,
            model,
            free_rec,
            reset,
            grammar,
            free_model,
            feed,
            partial,
            result,
            finish,
            _lib: lib,
        })
    }

    pub fn reset(&mut self) {
        unsafe {
            (self.reset)(self.rec);
        }
    }
    pub fn wake_score(&mut self, samples: &[i16]) -> Result<f64> {
        if samples.is_empty() {
            return Ok(0.);
        }
        unsafe {
            (self.reset)(self.grammar);
            if (self.feed)(self.grammar, samples.as_ptr(), samples.len().try_into()?) < 0 {
                return Err("Ошибка KWS".into());
            }
            let p = (self.finish)(self.grammar);
            if p.is_null() {
                return Err("Нет данных KWS".into());
            }
            let json: serde_json::Value = serde_json::from_slice(CStr::from_ptr(p).to_bytes())?;
            let first = &json["result"][0];
            Ok(if first["word"] == "аврора" {
                first["conf"].as_f64().unwrap_or_default()
            } else {
                0.
            })
        }
    }

    pub fn push(
        &mut self,
        pcm: &[i16],
        show_partial: bool,
    ) -> Result<Option<(bool, serde_json::Value)>> {
        // Empty slice explicitly flushes the last phrase.
        let (done, read) = if pcm.is_empty() {
            (true, self.finish)
        } else {
            match unsafe { (self.feed)(self.rec, pcm.as_ptr(), pcm.len().try_into()?) } {
                1 => (true, self.result),
                0 if show_partial => (false, self.partial),
                0 => return Ok(None),
                _ => return Err("Vosk отклонил блок PCM".into()),
            }
        };
        let ptr = unsafe { read(self.rec) };
        if ptr.is_null() {
            return Err("Нет результата Vosk".into());
        }
        Ok(Some((
            done,
            serde_json::from_slice(unsafe { CStr::from_ptr(ptr) }.to_bytes())?,
        )))
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        unsafe {
            (self.free_rec)(self.grammar);
            (self.free_rec)(self.rec);
            (self.free_model)(self.model);
        }
    }
}
