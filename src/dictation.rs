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
        fn tc_voice_poll(handle: *mut c_void, text: *mut *const c_char, peak: *mut f32) -> i32;
        fn tc_voice_drop(handle: *mut c_void);
    }
    pub struct Capture(*mut c_void);

    impl Capture {
        pub fn start() -> Self {
            // Called on the app main thread. Drop balances the retained TCVoice.
            Self(unsafe { tc_voice_start() })
        }

        pub fn poll(&self, partial: &mut String) -> Result<(i32,f32), &'static str> {
            let mut text = std::ptr::null();
            let mut peak = 0.0;
            // Speech callbacks also run on the main queue. Copy before returning to it.
            let state = unsafe { tc_voice_poll(self.0, &mut text, &mut peak) };
            if !text.is_null() {
                *partial = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
            }
            match state {
                0..=2 => Ok((state,peak)),
                3 => Err(t("Allow Microphone and Speech Recognition for TernaryCode in System Settings.")),
                4 => Err(t("Speech recognition or the microphone is unavailable. Check the input device and system language.")),
                6 => Err(t("Open the installed TernaryCode app to use dictation.")),
                _ => Err(t("Dictation stopped. Check the microphone and try again.")),
            }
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
    committed: String,
    partial: String,
    started: Option<Instant>,
    elapsed: Duration,
    pub samples: [f32; 128],
    #[cfg(target_os = "macos")]
    last_sample: Instant,
    pub pending: bool,
    pub visible: bool,
}

impl Dictation {
    pub fn start() -> Result<Option<Self>, &'static str> {
        #[cfg(target_os = "macos")]
        return Ok(Some(Self {
            capture: Some(native::Capture::start()),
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
    pub fn fixture() -> Self {
        Self {
            #[cfg(target_os = "macos")]
            capture: None,
            committed: String::new(), partial: "Check the mobile layout.".to_owned(),
            started: Some(Instant::now()), elapsed: Duration::from_secs(7),
            samples: std::array::from_fn(|i| ((i as f32*0.42).sin()*(i as f32*0.1).cos()).abs()),
            #[cfg(target_os = "macos")]
            last_sample: Instant::now(),
            pending: false, visible: true,
        }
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
        #[cfg(target_os = "macos")]
        {
            self.capture = Some(native::Capture::start());
            self.pending = true;
        }
    }

    pub fn poll(&mut self) -> Result<(), &'static str> {
        #[cfg(target_os = "macos")]
        if let Some(capture) = &self.capture {
            let (state,level) = capture.poll(&mut self.partial)?;
            if state==2 { self.suspend(); }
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
        Ok(())
    }
}
