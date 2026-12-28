//! Voice calls on this Mac: hears one thing at a time from any microphone, with macOS's speech
//! recognition on the device, and reads replies in one of the installed voices.

use std::cell::RefCell;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureAudioDataOutput, AVCaptureAudioDataOutputSampleBufferDelegate, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput,
    AVCaptureOutput, AVCaptureSession, AVMediaTypeAudio,
};
use objc2_avf_audio::{AVSpeechBoundary, AVSpeechSynthesisVoice, AVSpeechSynthesizer, AVSpeechSynthesizerDelegate, AVSpeechUtterance};
use objc2_core_media::CMSampleBuffer;
use objc2_foundation::{NSError, NSObject, NSString};
use objc2_speech::{
    SFSpeechAudioBufferRecognitionRequest, SFSpeechRecognitionResult, SFSpeechRecognitionTask, SFSpeechRecognizer, SFSpeechRecognizerAuthorizationStatus,
};
use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, Mutex};

/// How long to wait for the first word.
const SILENCE: Duration = Duration::from_secs(12);
/// How long a pause ends what's being said.
const PAUSE: Duration = Duration::from_secs(1);
/// How long macOS has to settle the last words.
const SETTLE: Duration = Duration::from_secs(5);
/// macOS's code for a recording without speech.
const NO_SPEECH: isize = 1110;

#[derive(Serialize)]
struct Choice {
    id: String,
    name: String,
}

/// The microphones and voices this Mac has.
#[derive(Serialize)]
pub struct Sound {
    mics: Vec<Choice>,
    voices: Vec<Choice>,
}

enum Heard {
    Words(String),
    Done(String),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Cue {
    SendNow,
    Cancel,
}

/// Only one microphone is open at a time: a cancelled one stops before the next one starts.
static MIC: Mutex<()> = Mutex::const_new(());

/// What a call is doing now.
enum Now {
    Listening(String, mpsc::UnboundedSender<Cue>),
    Speaking(Retained<AVSpeechSynthesizer>, Retained<Speech>),
}

thread_local! {
    /// Only on the main thread, which runs the commands below in the order the window sends them.
    static NOW: RefCell<Option<Now>> = const { RefCell::new(None) };
}

/// Stops what the call is doing, and starts keeping track of `next`.
fn switch(next: Option<Now>) {
    match NOW.replace(next) {
        Some(Now::Listening(_, cues)) => drop(cues.send(Cue::Cancel)),
        Some(Now::Speaking(speaker, speech)) => {
            unsafe {
                speaker.setDelegate(None);
                speaker.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate);
            }
            speech.tell("ended");
        }
        None => {}
    }
}

/// Waits until one thing is said, which is empty when nobody speaks. None once it's cancelled.
async fn one_thing(mut heard: mpsc::UnboundedReceiver<Heard>, mut cues: mpsc::UnboundedReceiver<Cue>, stop: impl Fn()) -> Result<Option<String>, String> {
    let mut words = String::new();
    let mut stopped = false;
    let wait = tokio::time::sleep(SILENCE);
    tokio::pin!(wait);
    loop {
        let settle = tokio::select! {
            cue = cues.recv() => match cue {
                Some(Cue::SendNow) => true,
                _ => return Ok(None),
            },
            heard = heard.recv() => match heard {
                Some(Heard::Words(now)) => {
                    if !now.is_empty() && now != words {
                        words = now;
                        if !stopped {
                            wait.as_mut().reset(tokio::time::Instant::now() + PAUSE);
                        }
                    }
                    false
                }
                Some(Heard::Done(last)) => return Ok(Some(if last.is_empty() { words } else { last })),
                Some(Heard::Failed(reason)) if !stopped => return Err(reason),
                _ => return Ok(Some(words)),
            },
            () = &mut wait => {
                if stopped || words.is_empty() {
                    return Ok(Some(words));
                }
                true
            }
        };
        if settle && !stopped {
            stopped = true;
            stop();
            wait.as_mut().reset(tokio::time::Instant::now() + SETTLE);
        }
    }
}

struct FeedIvars {
    request: Retained<SFSpeechAudioBufferRecognitionRequest>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[ivars = FeedIvars]
    struct Feed;

    unsafe impl NSObjectProtocol for Feed {}

    unsafe impl AVCaptureAudioDataOutputSampleBufferDelegate for Feed {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn captured(&self, _output: &AVCaptureOutput, buffer: &CMSampleBuffer, _connection: &AVCaptureConnection) {
            unsafe { self.ivars().request.appendAudioSampleBuffer(buffer) };
        }
    }
);

struct SpeechIvars {
    progress: Channel<&'static str>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[ivars = SpeechIvars]
    struct Speech;

    unsafe impl NSObjectProtocol for Speech {}

    unsafe impl AVSpeechSynthesizerDelegate for Speech {
        #[unsafe(method(speechSynthesizer:didStartSpeechUtterance:))]
        fn started(&self, _speaker: &AVSpeechSynthesizer, _words: &AVSpeechUtterance) {
            self.tell("started");
        }

        #[unsafe(method(speechSynthesizer:didFinishSpeechUtterance:))]
        fn finished(&self, _speaker: &AVSpeechSynthesizer, _words: &AVSpeechUtterance) {
            self.tell("ended");
        }

        #[unsafe(method(speechSynthesizer:didCancelSpeechUtterance:))]
        fn cancelled(&self, _speaker: &AVSpeechSynthesizer, _words: &AVSpeechUtterance) {
            self.tell("ended");
        }
    }
);

// SAFETY: all it holds is a channel, which takes messages from any thread.
unsafe impl Send for Speech {}
unsafe impl Sync for Speech {}

impl Speech {
    fn tell(&self, step: &'static str) {
        let _ = self.ivars().progress.send(step);
    }
}

/// A microphone, and the recognition it feeds.
struct Ear {
    session: Retained<AVCaptureSession>,
    request: Retained<SFSpeechAudioBufferRecognitionRequest>,
    task: Retained<SFSpeechRecognitionTask>,
    _recognizer: Retained<SFSpeechRecognizer>,
    _feed: Retained<Feed>,
}

// SAFETY: AVCaptureSession starts and stops from any thread, and Speech's requests and tasks take calls from any thread.
unsafe impl Send for Ear {}
unsafe impl Sync for Ear {}

impl Ear {
    /// Gets everything ready, with the microphone still off.
    fn new(mic: Option<&str>, heard: mpsc::UnboundedSender<Heard>) -> Result<Self, String> {
        unsafe {
            let recognizer = SFSpeechRecognizer::init(SFSpeechRecognizer::alloc()).ok_or("Speech recognition doesn't support this Mac's language.")?;
            if !recognizer.supportsOnDeviceRecognition() {
                return Err("This Mac can't transcribe your language on its own, and Grimoire won't send a call's audio to a server. Turning on Dictation in System Settings, Keyboard may download what it needs.".into());
            }
            if !recognizer.isAvailable() {
                return Err("Speech recognition isn't available right now. Try again in a moment.".into());
            }
            let kind = AVMediaTypeAudio.ok_or("This Mac has no microphone.")?;
            // A microphone that's gone gives way to the Mac's own choice.
            let device = mic
                .and_then(|id| AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(id)))
                .or_else(|| AVCaptureDevice::defaultDeviceWithMediaType(kind))
                .ok_or("No microphone was found.")?;
            let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device).map_err(|e| format!("The microphone isn't available: {}", e.localizedDescription()))?;

            let request = SFSpeechAudioBufferRecognitionRequest::new();
            request.setRequiresOnDeviceRecognition(true);
            request.setShouldReportPartialResults(true);
            if objc2::available!(macos = 13.0) {
                request.setAddsPunctuation(true);
            }
            let feed = Feed::alloc().set_ivars(FeedIvars { request: request.clone() });
            let feed: Retained<Feed> = msg_send![super(feed), init];
            let output = AVCaptureAudioDataOutput::new();
            output.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*feed)), Some(&DispatchQueue::new("dev.talix.grimoire.call", DispatchQueueAttr::SERIAL)));
            let session = AVCaptureSession::new();
            if !session.canAddInput(&input) || !session.canAddOutput(&output) {
                return Err("The microphone isn't available.".into());
            }
            session.addInput(&input);
            session.addOutput(&output);

            let results = RcBlock::new(move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
                let event = match (result.as_ref(), error.as_ref()) {
                    (Some(result), _) => {
                        let words = result.bestTranscription().formattedString().to_string();
                        if result.isFinal() { Heard::Done(words) } else { Heard::Words(words) }
                    }
                    (None, Some(error)) if error.code() == NO_SPEECH => Heard::Done(String::new()),
                    (None, Some(error)) => Heard::Failed(format!("Speech recognition stopped: {}", error.localizedDescription())),
                    (None, None) => return,
                };
                let _ = heard.send(event);
            });
            let task = recognizer.recognitionTaskWithRequest_resultHandler(&request, &results);
            Ok(Self { session, request, task, _recognizer: recognizer, _feed: feed })
        }
    }

    /// Blocks until the microphone is on.
    fn start(&self) {
        unsafe { self.session.startRunning() };
    }

    /// Turns the microphone off and lets the recognition finish with what it has.
    fn stop(&self) {
        unsafe {
            self.session.stopRunning();
            self.request.endAudio();
        }
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        unsafe {
            self.session.stopRunning();
            self.task.cancel();
        }
    }
}

/// Asks for the microphone and speech recognition the first time. Blocks until the person answers.
fn allow() -> Result<(), String> {
    use crate::mac_apps::native::{has_usage_text, wait_for_answer};
    if !has_usage_text("NSMicrophoneUsageDescription") || !has_usage_text("NSSpeechRecognitionUsageDescription") {
        return Err("This copy of Grimoire can't ask for the microphone. Use the installed Grimoire app.".into());
    }
    let denied = |what: &str| Err(format!("Grimoire needs {what} for calls. Allow it in System Settings, Privacy & Security."));
    unsafe {
        let kind = AVMediaTypeAudio.ok_or("This Mac has no microphone.")?;
        let mic = match AVCaptureDevice::authorizationStatusForMediaType(kind) {
            AVAuthorizationStatus::Authorized => true,
            AVAuthorizationStatus::NotDetermined => {
                wait_for_answer(|done| AVCaptureDevice::requestAccessForMediaType_completionHandler(kind, &RcBlock::new({
                    let done = done.copy();
                    move |granted: Bool| done.call((granted, std::ptr::null_mut()))
                })))
            }
            _ => false,
        };
        if !mic {
            return denied("the microphone");
        }
        let speech = match SFSpeechRecognizer::authorizationStatus() {
            SFSpeechRecognizerAuthorizationStatus::Authorized => true,
            SFSpeechRecognizerAuthorizationStatus::NotDetermined => {
                wait_for_answer(|done| SFSpeechRecognizer::requestAuthorization(&RcBlock::new({
                    let done = done.copy();
                    move |status| done.call((Bool::new(status == SFSpeechRecognizerAuthorizationStatus::Authorized), std::ptr::null_mut()))
                })))
            }
            _ => false,
        };
        if speech { Ok(()) } else { denied("speech recognition") }
    }
}

// What replaced this call needs macOS 14, and naming its device types would keep the app from opening on older ones.
#[allow(deprecated)]
fn microphones() -> Vec<Choice> {
    unsafe {
        let Some(kind) = AVMediaTypeAudio else { return Vec::new() };
        AVCaptureDevice::devicesWithMediaType(kind).iter().map(|d| Choice { id: d.uniqueID().to_string(), name: d.localizedName().to_string() }).collect()
    }
}

/// The installed voices for this Mac's language, best first, without the old robotic ones.
fn voices() -> Vec<Choice> {
    let (language, mut list) = unsafe {
        let list: Vec<_> = AVSpeechSynthesisVoice::speechVoices()
            .iter()
            .map(|v| (v.quality().0, v.name().to_string(), v.language().to_string(), v.identifier().to_string()))
            .collect();
        (AVSpeechSynthesisVoice::currentLanguageCode().to_string(), list)
    };
    let short = |code: &str| code.split('-').next().unwrap_or_default().to_string();
    list.retain(|(_, _, lang, id)| short(lang) == short(&language) && !id.contains("speech.synthesis") && !id.contains("eloquence"));
    list.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut seen = std::collections::HashSet::new();
    list.retain(|(_, name, lang, _)| seen.insert((name.clone(), lang.clone())));
    list.into_iter()
        .map(|(_, name, lang, id)| {
            let region = lang.split('-').nth(1).filter(|_| lang != language);
            Choice { id, name: region.map_or(name.clone(), |region| format!("{name} ({region})")) }
        })
        .collect()
}

#[tauri::command]
pub async fn call_sound() -> Result<Sound, String> {
    tokio::task::spawn_blocking(|| Sound { mics: microphones(), voices: voices() }).await.map_err(|e| e.to_string())
}

/// Listens until one thing is said, and sends it once: empty when nobody spoke, and null when it was cancelled.
#[tauri::command]
pub fn call_listen(window: tauri::WebviewWindow, mic: Option<String>, heard: Channel<Result<Option<String>, String>>) -> Result<(), String> {
    // A question dictated in the picker must not take the microphone away from a call.
    if window.label() == crate::point::LABEL && NOW.with_borrow(|now| match now {
        Some(Now::Listening(_, cues)) => !cues.is_closed(),
        // SAFETY: commands and the synthesizer are on the main thread.
        Some(Now::Speaking(speaker, _)) => unsafe { speaker.isSpeaking() },
        None => false,
    }) {
        return Err("Finish your voice call before dictating a question.".into());
    }
    let (cues, cued) = mpsc::unbounded_channel();
    switch(Some(Now::Listening(window.label().into(), cues)));
    tauri::async_runtime::spawn(async move {
        let _ = heard.send(listen(mic, cued).await);
    });
    Ok(())
}

/// Closing a picker by shortcut or Escape must stop only its own microphone.
pub fn stop_dictation() {
    if NOW.with_borrow(|now| matches!(now, Some(Now::Listening(owner, _)) if owner == crate::point::LABEL)) {
        switch(None);
    }
}

async fn listen(mic: Option<String>, cued: mpsc::UnboundedReceiver<Cue>) -> Result<Option<String>, String> {
    let (tx, heard) = mpsc::unbounded_channel();
    tokio::task::spawn_blocking(allow).await.map_err(|e| e.to_string())??;
    let _only = MIC.lock().await;
    let ready = move || {
        let ear = Ear::new(mic.as_deref(), tx)?;
        // The person may have muted or hung up by now.
        if !cued.is_closed() {
            ear.start();
        }
        Ok::<_, String>((ear, cued))
    };
    let (ear, cued) = tokio::task::spawn_blocking(ready).await.map_err(|e| e.to_string())??;
    let said = one_thing(heard, cued, || ear.stop()).await;
    let _ = tokio::task::spawn_blocking(move || drop(ear)).await;
    said
}

/// Ends what's being said right away, instead of after a pause.
#[tauri::command]
pub fn call_send_now(window: tauri::WebviewWindow) {
    NOW.with_borrow(|now| {
        if let Some(Now::Listening(owner, cues)) = now {
            if owner == window.label() {
                let _ = cues.send(Cue::SendNow);
            }
        }
    });
}

/// Reads `text` aloud. Sends "started" once it can be heard, and "ended" when it's done or stopped.
#[tauri::command]
pub fn call_speak(text: String, voice: Option<String>, progress: Channel<&'static str>) {
    unsafe {
        let words = AVSpeechUtterance::speechUtteranceWithString(&NSString::from_str(&text));
        let chosen = voice.and_then(|id| AVSpeechSynthesisVoice::voiceWithIdentifier(&NSString::from_str(&id)));
        words.setVoice(chosen.or_else(|| AVSpeechSynthesisVoice::voiceWithLanguage(Some(&AVSpeechSynthesisVoice::currentLanguageCode()))).as_deref());
        let speech = Speech::alloc().set_ivars(SpeechIvars { progress });
        let speech: Retained<Speech> = msg_send![super(speech), init];
        let speaker = AVSpeechSynthesizer::new();
        speaker.setDelegate(Some(ProtocolObject::from_ref(&*speech)));
        switch(Some(Now::Speaking(speaker.clone(), speech)));
        speaker.speakUtterance(&words);
    }
}

/// Stops listening and speaking.
#[tauri::command]
pub fn call_quiet() {
    switch(None);
}

/// Ends a call when its window closes.
pub fn hang_up(app: &AppHandle) {
    let _ = app.emit("call_ended", ());
    switch(None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn closing_the_picker_cancels_only_its_own_dictation() {
        let (mic, mut cues) = mpsc::unbounded_channel();
        switch(Some(Now::Listening("main".into(), mic)));
        stop_dictation();
        assert!(matches!(cues.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
        let (mic, mut cues) = mpsc::unbounded_channel();
        switch(Some(Now::Listening(crate::point::LABEL.into(), mic)));
        stop_dictation();
        assert!(matches!(cues.try_recv(), Ok(Cue::Cancel)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_pause_ends_what_is_said() {
        let run = |events: Vec<(u64, Heard)>, cues: Vec<(u64, Cue)>| async move {
            let (tx, heard) = mpsc::unbounded_channel();
            let (cue_tx, cued) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                for (after, event) in events {
                    tokio::time::sleep(Duration::from_millis(after)).await;
                    let _ = tx.send(event);
                }
                std::future::pending::<()>().await;
            });
            tokio::spawn(async move {
                for (after, cue) in cues {
                    tokio::time::sleep(Duration::from_millis(after)).await;
                    let _ = cue_tx.send(cue);
                }
                std::future::pending::<()>().await;
            });
            let (started, stops) = (tokio::time::Instant::now(), Cell::new(0));
            let said = one_thing(heard, cued, || stops.set(stops.get() + 1)).await;
            (said, stops.get(), started.elapsed().as_secs())
        };
        let words = |text: &str| Heard::Words(text.into());
        let ok = |text: &str| Ok(Some(text.to_string()));

        // Words keep it open, a one-second pause ends it, and the settled text wins.
        assert_eq!(run(vec![(5000, words("what's")), (700, words("what's next")), (1300, Heard::Done("What's next?".into()))], vec![]).await, (ok("What's next?"), 1, 7));
        assert_eq!(run(vec![(1000, words("hello"))], vec![]).await, (ok("hello"), 1, 7), "macOS never settles it");
        assert_eq!(run(vec![], vec![]).await, (ok(""), 0, 12), "nobody spoke");
        assert_eq!(run(vec![(100, words("go"))], vec![(200, Cue::SendNow), (100, Cue::SendNow)]).await.1, 1);
        assert_eq!(run(vec![(100, words("never mind"))], vec![(500, Cue::Cancel)]).await, (Ok(None), 0, 0));
        assert_eq!(run(vec![(100, Heard::Failed("no".into()))], vec![]).await, (Err("no".into()), 0, 0));
    }

    #[test]
    fn lists_voices_once_and_without_the_robotic_ones() {
        let list = voices();
        assert!(list.iter().all(|v| !v.id.contains("speech.synthesis")));
        let mut names: Vec<_> = list.iter().map(|v| &v.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), list.len());
    }
}
