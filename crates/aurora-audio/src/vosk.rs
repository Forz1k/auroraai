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
        let free_rec = *lib.get(b"vosk_recognizer_free")?;
        let feed = *lib.get(b"vosk_recognizer_accept_waveform_s")?;
        let partial = *lib.get(b"vosk_recognizer_partial_result")?;
        let result = *lib.get(b"vosk_recognizer_result")?;
        let finish = *lib.get(b"vosk_recognizer_final_result")?;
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
        Ok(Self {
            rec,
            model,
            free_rec,
            free_model,
            feed,
            partial,
            result,
            finish,
            _lib: lib,
        })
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
            (self.free_rec)(self.rec);
            (self.free_model)(self.model);
        }
    }
}
