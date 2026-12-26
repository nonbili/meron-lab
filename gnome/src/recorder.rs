//! Recording a voice message. GStreamer's own `gst-launch-1.0` does it: GTK
//! plays sound with GStreamer already, but has nothing to record with.

use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// As long as a voice message may be, as in Meron.
const LONGEST: Duration = Duration::from_secs(30 * 60);

/// What a recording is made into.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Kind {
    encoder: &'static str,
    muxer: &'static str,
    mime: &'static str,
    ending: &'static str,
}

const fn aac(encoder: &'static str) -> Kind {
    Kind {
        encoder,
        muxer: "mp4mux",
        mime: "audio/mp4",
        ending: "m4a",
    }
}

/// Best first: every service's apps play AAC.
const KINDS: [Kind; 4] = [
    aac("fdkaacenc"),
    aac("avenc_aac"),
    aac("voaacenc"),
    Kind {
        encoder: "opusenc",
        muxer: "oggmux",
        mime: "audio/ogg",
        ending: "ogg",
    },
];

fn has(element: &str) -> bool {
    Command::new("gst-inspect-1.0")
        .args(["--exists", element])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// The first kind that can be made here.
fn kind() -> Option<Kind> {
    static KIND: OnceLock<Option<Kind>> = OnceLock::new();
    *KIND.get_or_init(|| {
        glib::find_program_in_path("gst-launch-1.0")?;
        if !has("autoaudiosrc") {
            return None;
        }
        let made = |kind: &&Kind| has(kind.encoder) && has(kind.muxer);
        KINDS.iter().find(made).copied()
    })
}

/// Whether there is what it takes to record.
pub async fn is_available() -> bool {
    gio::spawn_blocking(|| kind().is_some())
        .await
        .unwrap_or(false)
}

/// What `gst-launch-1.0` is told, each on its own: a path is taken as it is.
fn pipeline(source: &str, kind: Kind, to: &Path) -> Vec<String> {
    let mut args: Vec<String> = format!(
        "-q -e {source} ! queue ! audioconvert ! audioresample ! \
         audio/x-raw,channels=1,rate=48000 ! {} bitrate=64000 ! {} ! filesink",
        kind.encoder, kind.muxer
    )
    .split_whitespace()
    .map(str::to_string)
    .collect();
    args.push(format!("location={}", to.display()));
    args
}

/// A sound that was recorded.
#[derive(Clone, Debug, PartialEq)]
pub struct Voice {
    pub path: PathBuf,
    pub mime: &'static str,
    pub duration_ms: i64,
}

/// A recording under way.
pub struct Recording {
    pid: i32,
    path: PathBuf,
    mime: &'static str,
    started: Instant,
    /// How long it is, once it was told to end or did.
    took: Cell<Option<Duration>>,
    limit: RefCell<Option<glib::SourceId>>,
    /// Closed as the program is gone.
    over: async_channel::Receiver<()>,
}

/// Remove a recording, and its folder.
pub fn remove(path: &Path) {
    let _ = std::fs::remove_file(path);
    if let Some(folder) = path.parent() {
        let _ = std::fs::remove_dir(folder);
    }
}

impl Recording {
    /// Record from the microphone into `folder`. `ended` is told when it ends
    /// by itself: the microphone is gone, or it is as long as it may be.
    pub fn start(folder: &Path, ended: impl FnOnce() + 'static) -> Result<Rc<Recording>, String> {
        Recording::of("autoaudiosrc", folder, ended)
    }

    fn of(
        source: &str,
        folder: &Path,
        ended: impl FnOnce() + 'static,
    ) -> Result<Rc<Recording>, String> {
        let kind = kind().ok_or("Recording needs GStreamer’s tools and an AAC or Opus encoder")?;
        let stamp = chrono::Local::now().format("%Y-%m-%d-%H%M%S");
        // In a folder of its own: another may begin within the same second.
        let folder = folder.join(glib::uuid_string_random());
        std::fs::create_dir_all(&folder).map_err(|err| err.to_string())?;
        let path = folder.join(format!("voice-note-{stamp}.{}", kind.ending));
        let mut command = Command::new("gst-launch-1.0");
        command
            .args(pipeline(source, kind, &path))
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        // SAFETY: only makes a system call, as is allowed between fork and
        // exec. The microphone mustn't stay open if this app dies.
        unsafe {
            command.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
        let child = command.spawn().map_err(|err| err.to_string())?;
        let pid = child.id() as i32;
        let (open, over) = async_channel::bounded::<()>(1);
        let recording = Rc::new(Recording {
            pid,
            path,
            mime: kind.mime,
            started: Instant::now(),
            took: Cell::new(None),
            limit: RefCell::default(),
            over,
        });
        let weak = Rc::downgrade(&recording);
        let gone = glib::child_watch_future(glib::Pid(pid));
        glib::spawn_future_local(async move {
            gone.await;
            open.close();
            if let Some(this) = weak.upgrade()
                && this.took.get().is_none()
            {
                this.end();
                ended();
            }
        });
        let weak = Rc::downgrade(&recording);
        let limit = glib::timeout_add_local_once(LONGEST, move || {
            if let Some(this) = weak.upgrade() {
                this.limit.take();
                // Not marked as asked for: `ended` is told.
                this.interrupt();
            }
        });
        recording.limit.replace(Some(limit));
        Ok(recording)
    }

    pub fn so_far(&self) -> Duration {
        self.took.get().unwrap_or_else(|| self.started.elapsed())
    }

    /// Have the program finish the file. Once it is gone its number may be
    /// another's.
    fn interrupt(&self) {
        if !self.over.is_closed() {
            // SAFETY: a plain system call on a child not waited for yet.
            unsafe { libc::kill(self.pid, libc::SIGINT) };
        }
    }

    fn end(&self) {
        if self.took.get().is_none() {
            self.took.set(Some(self.started.elapsed()));
        }
        if let Some(limit) = self.limit.take() {
            limit.remove();
        }
    }

    /// End it, if it goes on: what was said.
    pub async fn stop(&self) -> Result<Voice, String> {
        self.end();
        self.interrupt();
        // Nothing is ever sent: this ends as the channel is closed.
        let over = glib::future_with_timeout(Duration::from_secs(10), self.over.recv()).await;
        if over.is_err() {
            // SAFETY: as in `interrupt`.
            unsafe { libc::kill(self.pid, libc::SIGKILL) };
            remove(&self.path);
            return Err("The recording couldn’t be finished".into());
        }
        // Without its end, a file cut short can't be played.
        if !std::fs::metadata(&self.path).is_ok_and(|file| file.len() > 0) {
            remove(&self.path);
            return Err("Couldn’t record. Is a microphone connected?".into());
        }
        Ok(Voice {
            path: self.path.clone(),
            mime: self.mime,
            duration_ms: self.so_far().as_millis() as i64,
        })
    }

    /// End it and drop it.
    pub fn cancel(self: Rc<Self>) {
        glib::spawn_future_local(async move {
            if let Ok(voice) = self.stop().await {
                remove(&voice.path);
            }
        });
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.end();
        self.interrupt();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_one_argument() {
        let args = pipeline("autoaudiosrc", KINDS[0], Path::new("/tmp/a b/!x.m4a"));
        assert_eq!(args.last().unwrap(), "location=/tmp/a b/!x.m4a");
        assert!(args.contains(&"fdkaacenc".to_string()));
    }

    /// Records a test tone where GStreamer's tools are.
    #[test]
    fn a_recording_is_finished_as_it_is_stopped() {
        if kind().is_none() {
            return;
        }
        let folder = std::env::temp_dir().join(format!("meron-voice-{}", std::process::id()));
        let context = glib::MainContext::new();
        let of = folder.clone();
        let voice = context
            .with_thread_default(|| {
                context.block_on(async move {
                    let tone = "audiotestsrc is-live=true";
                    let recording = Recording::of(tone, &of, || panic!("ended by itself")).unwrap();
                    glib::timeout_future(Duration::from_millis(900)).await;
                    recording.stop().await.unwrap()
                })
            })
            .unwrap();
        let bytes = std::fs::read(&voice.path).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        assert!((900..5000).contains(&voice.duration_ms));
        // An MP4 has its index only once it is finished.
        let whole = |mark: &[u8]| bytes.windows(4).any(|four| four == mark);
        assert!(whole(b"moov") || whole(b"OggS"));
    }
}
