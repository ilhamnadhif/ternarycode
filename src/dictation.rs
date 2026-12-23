//! A recording is local to one chat. Partial transcripts stay out of saved
//! drafts and companion sync until the user accepts them.
use crate::i18n::t;
use std::time::{Duration, Instant};

pub const AVAILABLE: bool = cfg!(any(target_os = "macos", windows));

#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use std::ffi::{CStr, c_char, c_void};
    unsafe extern "C" {
        fn tc_voice_start() -> *mut c_void;
        fn tc_voice_poll(handle: *mut c_void, text: *mut *const c_char, peak: *mut f32, failure: *mut *const c_char) -> i32;
        fn tc_voice_finish(handle: *mut c_void);
        fn tc_voice_drop(handle: *mut c_void);
    }
    pub struct Capture(*mut c_void);

    impl Capture {
        pub fn start() -> Self {
            // Called on the app main thread. Drop balances the retained TCVoice.
            Self(unsafe { tc_voice_start() })
        }

        pub fn finish(&self) {
            // The main queue still owns the task until its final callback or Drop.
            unsafe { tc_voice_finish(self.0) }
        }

        pub fn poll(&self, partial: &mut String) -> Result<(i32,f32), String> {
            let mut text = std::ptr::null();
            let mut peak = 0.0;
            let mut failure = std::ptr::null();
            // Speech callbacks also run on the main queue. Copy before returning to it.
            let state = unsafe { tc_voice_poll(self.0, &mut text, &mut peak, &mut failure) };
            if !text.is_null() {
                *partial = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
            }
            let message = match state {
                0..=2 => return Ok((state,peak)),
                3 => t("Allow Speech Recognition for TernaryCode in System Settings → Privacy & Security."),
                4 => t("Speech recognition is unavailable. Check your dictation language in System Settings."),
                6 => t("Open the installed TernaryCode app to use dictation."),
                7 => t("Allow Microphone for TernaryCode in System Settings → Privacy & Security."),
                8 => t("Check the microphone in System Settings → Sound → Input."),
                9 => t("No speech detected. Try speaking closer to the microphone."),
                _ => t("Dictation stopped."),
            };
            if failure.is_null() { return Err(message.to_owned()); }
            // The native object owns both strings until the capture is dropped.
            let detail = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
            Err(format!("{message} {detail}"))
        }
    }
    impl Drop for Capture {
        fn drop(&mut self) {
            // Sole owner. This stops the input tap even when the chat closes.
            unsafe { tc_voice_drop(self.0) }
        }
    }
}

pub struct Dictation {
    #[cfg(target_os = "macos")]
    capture: Option<native::Capture>,
    finishing: Option<Instant>,
    pub insert_after_finish: bool,
    committed: String,
    partial: String,
    started: Option<Instant>,
    elapsed: Duration,
    pub samples: [f32; 128],
    #[cfg(target_os = "macos")]
    last_sample: Instant,
    pub error: Option<String>,
    #[cfg(debug_assertions)]
    simulated: bool,
    pub pending: bool,
    pub visible: bool,
}

impl Dictation {
    pub fn start() -> Result<Option<Self>, &'static str> {
        #[cfg(target_os = "macos")]
        return Ok(Some(Self {
            capture: Some(native::Capture::start()),
            error: None,
            #[cfg(debug_assertions)]
            simulated: false,
            finishing: None, insert_after_finish: false,
            committed: String::new(), partial: String::new(), started: None,
            elapsed: Duration::ZERO, samples: [0.0;128], last_sample: Instant::now(), pending: true, visible: true,
        }));
        #[cfg(windows)]
        {
            // Windows owns its voice typing UI and inserts recognized text into the focused editor.
            use windows::Win32::UI::Input::KeyboardAndMouse::*;
            let key = |vk, flags| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, ..Default::default() } },
            };
            let keys = [key(VK_LWIN,KEYBD_EVENT_FLAGS(0)),key(VK_H,KEYBD_EVENT_FLAGS(0)),
                        key(VK_H,KEYEVENTF_KEYUP),key(VK_LWIN,KEYEVENTF_KEYUP)];
            // The four initialized events are submitted together on explicit mic click.
            if unsafe { SendInput(&keys,std::mem::size_of::<INPUT>() as i32) } != 4 {
                return Err(t("Press Windows + H to open voice typing."));
            }
            Ok(None)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        Err(t("Voice typing is unavailable on this platform."))
    }

    #[cfg(debug_assertions)]
    pub fn fixture(failed: bool) -> Self {
        let mut d = Self {
            #[cfg(target_os = "macos")]
            capture: None,
            finishing: None, insert_after_finish: false,
            committed: String::new(), partial: "Check the mobile layout.".to_owned(),
            started: Some(Instant::now()), elapsed: Duration::from_secs(7),
            samples: std::array::from_fn(|i| ((i as f32*0.42).sin()*(i as f32*0.1).cos()).abs()),
            #[cfg(target_os = "macos")]
            last_sample: Instant::now(),
            pending: false, visible: true, error: None, simulated: true,
        };
        if failed {
            d.partial.clear();
            d.fail(t("No speech detected. Try speaking closer to the microphone.").into());
        }
        d
    }

    #[cfg(any(target_os = "macos", debug_assertions))]
    fn fail(&mut self, message: String) {
        self.finish_segment();
        self.error = Some(message);
    }

    pub fn preview(&self, draft: &str) -> String {
        let mut text = self.text(draft);
        if let Some(message) = &self.error {
            if !text.is_empty() { text.push('\n'); }
            text.push_str(message);
        }
        text
    }

    pub fn text(&self, draft: &str) -> String {
        let mut text = draft.to_owned();
        for part in [&self.committed,&self.partial] {
            let part = part.trim();
            if part.is_empty() { continue; }
            if !text.is_empty() && !text.ends_with(char::is_whitespace) { text.push(' '); }
            text.push_str(part);
        }
        text
    }

    pub fn seconds(&self) -> u64 {
        (self.elapsed+self.started.map_or(Duration::ZERO,|t|t.elapsed())).as_secs()
    }

    pub fn paused(&self) -> bool { !self.pending && self.started.is_none() }

    pub fn suspend(&mut self) {
        if self.finishing.is_some() { return; }
        #[cfg(target_os = "macos")]
        if let Some(capture) = &self.capture && let Some(start) = self.started.take() {
            self.elapsed += start.elapsed();
            capture.finish();
            self.finishing = Some(Instant::now());
            self.pending = true;
            return;
        }
        self.finish_segment();
    }

    fn finish_segment(&mut self) {
        self.finishing = None;
        #[cfg(target_os = "macos")]
        { self.capture = None; }
        self.pending = false;
        if let Some(start) = self.started.take() { self.elapsed += start.elapsed(); }
        if !self.partial.is_empty() {
            self.committed = self.text("");
            self.partial.clear();
        }
    }

    pub fn resume(&mut self) {
        self.error = None;
        #[cfg(debug_assertions)]
        if self.simulated {
            self.started = Some(Instant::now());
            self.partial = "Check the mobile layout.".to_string();
            #[cfg(target_os = "macos")]
            return;
        }
        #[cfg(target_os = "macos")]
        {
            self.capture = Some(native::Capture::start());
            self.pending = true;
        }
    }

    pub fn poll(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(capture) = &self.capture {
            let (state,level) = match capture.poll(&mut self.partial) {
                Ok(sample) => sample,
                Err(message) => return self.fail(message),
            };
            if state == 2 || self.finishing.is_some_and(|start| start.elapsed() >= Duration::from_secs(2)) {
                self.finish_segment();
                return;
            }
            if self.finishing.is_some() { return; }
            if state==1 {
                self.pending = false;
                self.started.get_or_insert_with(Instant::now);
                if self.last_sample.elapsed() >= Duration::from_millis(40) {
                    self.samples.rotate_left(1);
                    self.samples[127] = (level*4.0).sqrt().min(1.0);
                    self.last_sample = Instant::now();
                }
            }
        }
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    #[test]
    fn a_recognition_error_preserves_text_without_inserting_the_error() {
        let mut d = Dictation::fixture(false);
        d.fail("Input disconnected".to_owned());
        d.suspend();
        assert!(d.paused());
        assert!(d.preview("Draft").ends_with("Input disconnected"));
        assert_eq!(d.text("Draft"), "Draft Check the mobile layout.");
        d.resume();
        assert!(d.error.is_none());
        d.partial = "Then check desktop.".into();
        assert_eq!(d.text("Draft"), "Draft Check the mobile layout. Then check desktop.");
    }
}
