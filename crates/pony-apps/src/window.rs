//! A program with a window, on Windows.
//!
//! It is read and used through UI Automation, which screen readers use too, and through messages to
//! the window. Neither moves the user's mouse nor needs the window in front, so they can go on
//! working. The price is that a program which reads the keyboard or the mouse directly, as some
//! games do, does not notice the steps. For those, a step can be taken with the real ones.

mod capture;
mod display;
mod hand;
mod messages;
mod owned;
mod reacts;
mod real;

use std::{
    process::Stdio,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use base64::{Engine, prelude::BASE64_STANDARD};
use pony_protocol::model::ImageData;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    sync::oneshot,
    time::{sleep, timeout},
};

use crate::{App, Do, Group, Look, Picture, Step, clicks::Clicks};

use hand::Hand;
use owned::{Before, Owned};

/// A first start may have to build the program.
const START_TIME: Duration = Duration::from_secs(180);
const ANSWER_TIME: Duration = Duration::from_secs(45);
const MAX_PRINTED: usize = 3_000;
const SMALL_PICTURE: usize = 240;

pub struct Window {
    child: Child,
    group: Arc<Group>,
    printed: Arc<Mutex<Vec<u8>>>,
    /// The thread that talks to the window. It ends when this is dropped.
    work: mpsc::Sender<Job>,
    before: Option<Picture>,
    clicks: Clicks,
    /// The window of a program outside the group that this one started or handed its work to.
    handed: Option<isize>,
    /// Whether there were steps since the last look that the program may have ignored.
    may_ignore: bool,
}

type Job = Box<dyn FnOnce(&mut Hand) + Send>;

impl Window {
    /// Starts a command and waits until it shows a window.
    pub async fn open(mut command: Command) -> Result<Self, String> {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let cannot = |error: std::io::Error| format!("Cannot start it: {error}");
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .kill_on_drop(true);
        // Programs of the Store do not even show a window while the screens are off. If this fails, the
        // look at the window says so.
        let _ = tokio::task::spawn_blocking(display::wake).await;
        let before = Before::now();
        let mut child = command.spawn().map_err(cannot)?;
        let group = Arc::new(Group::new(&child).map_err(cannot)?);
        let printed = Arc::default();
        tokio::spawn(collect(child.stdout.take(), Arc::clone(&printed)));
        tokio::spawn(collect(child.stderr.take(), Arc::clone(&printed)));
        let (work, jobs) = mpsc::channel::<Job>();
        std::thread::spawn(move || {
            if let Ok(mut hand) = Hand::new() {
                for job in jobs {
                    job(&mut hand);
                }
            }
        });
        let mut window = Window {
            child,
            group,
            printed,
            work,
            before: None,
            clicks: Clicks::default(),
            handed: None,
            may_ignore: false,
        };
        let started = Instant::now();
        loop {
            let owned = window.owned();
            if !owned.windows().is_empty() {
                break;
            }
            window.handed = before.new_from(&owned.processes);
            if window.handed.is_some() {
                break;
            }
            let ended = window.child.try_wait().map_err(cannot)?;
            if owned.processes.is_empty()
                && let Some(status) = ended
            {
                if status.success() {
                    let new = tokio::task::spawn_blocking(move || before.wait_for_new()).await;
                    window.handed = new.ok().flatten();
                }
                if window.handed.is_some() {
                    break;
                }
                // The last output may still be on its way.
                sleep(Duration::from_millis(200)).await;
                let printed = window.take_printed().unwrap_or_default();
                return Err(format!(
                    "The program ended without showing a new window. If it only passed its work \
                     on to a program that was open before, that one belongs to the person. It \
                     printed:\n{printed}"
                ));
            }
            if started.elapsed() > START_TIME {
                let printed = window.take_printed().unwrap_or_default();
                return Err(format!(
                    "No window came up. The program printed:\n{printed}"
                ));
            }
            sleep(Duration::from_millis(100)).await;
        }
        // Windows are often still empty at first.
        sleep(Duration::from_millis(800)).await;
        Ok(window)
    }

    fn owned(&self) -> Owned {
        Owned {
            processes: self.group.processes(),
            handed: self.handed,
        }
    }

    fn take_printed(&self) -> Option<String> {
        let bytes = std::mem::take(&mut *self.printed.lock().unwrap());
        let text = String::from_utf8_lossy(&bytes);
        let text = text.trim();
        // The end says why something failed.
        let mut from = text.len().saturating_sub(MAX_PRINTED);
        while !text.is_char_boundary(from) {
            from += 1;
        }
        (!text.is_empty()).then(|| text[from..].to_owned())
    }

    async fn ask<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Hand, &Owned) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let (sender, answer) = oneshot::channel();
        let owned = self.owned();
        let gone = || "The window can no longer be reached.".to_owned();
        self.work
            .send(Box::new(move |hand| {
                let _ = sender.send(job(hand, &owned));
            }))
            .map_err(|_| gone())?;
        match timeout(ANSWER_TIME, answer).await {
            Ok(answer) => answer.map_err(|_| gone())?,
            Err(_) => Err("The program does not answer. It may hang.".into()),
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // The processes of the program itself end with their group.
        if let Some(window) = self.handed {
            owned::close(window);
        }
    }
}

async fn collect(pipe: Option<impl AsyncRead + Unpin>, printed: Arc<Mutex<Vec<u8>>>) {
    const MAX_KEPT: usize = 256 * 1024;
    let Some(mut pipe) = pipe else { return };
    let mut buffer = vec![0; 8 * 1024];
    while let Ok(count @ 1..) = pipe.read(&mut buffer).await {
        let mut printed = printed.lock().unwrap();
        printed.extend_from_slice(&buffer[..count]);
        let extra = printed.len().saturating_sub(MAX_KEPT);
        printed.drain(..extra);
    }
}

#[async_trait]
impl App for Window {
    async fn step(&mut self, step: &Step) -> Result<Option<String>, String> {
        let hold = match step.action {
            Do::Wait => {
                sleep(step.seconds(1.0)).await;
                return Ok(None);
            }
            Do::Zoom => {
                let target = step.target()?.to_owned();
                let point = self.ask(move |hand, owned| hand.point(&target, Hand::front(owned)?));
                let (x, y) = point.await?;
                self.clicks.zoom_to((x.into(), y.into()));
                return Ok(None);
            }
            Do::RunJs | Do::Reload => {
                return Err(
                    "This only works for pages. To start a program again, open it again.".into(),
                );
            }
            _ => step.seconds(0.05),
        };
        let own = step.clone();
        let note = self.ask(move |hand, owned| match own.real {
            true => hand.real_step(&own, hold, owned),
            false => hand.step(&own, hold, owned),
        });
        let note = note.await?;
        self.clicks.add(step);
        self.may_ignore |= !step.real && step.action != Do::Resize;
        sleep(Duration::from_millis(150)).await;
        Ok(note)
    }

    async fn look(&mut self, max: usize, with_image: bool) -> Result<Look, String> {
        sleep(Duration::from_millis(200)).await;
        let mut look = Look::default();
        let owned = self.owned();
        if owned.windows().is_empty() {
            let status = self.child.try_wait().ok().flatten();
            look.text = match (owned.has_ended(), status) {
                (true, Some(status)) => format!("The program has ended ({status})."),
                _ => "The program still runs, but has no window.".into(),
            };
        } else {
            let seen = self.ask(move |hand, owned| hand.look(owned, max)).await?;
            look.text = seen.text;
            look.draws = seen.is_silent;
            if let Some(mut picture) = seen.picture {
                let small = picture.shrink(SMALL_PICTURE);
                let changed = self.before.as_ref().and_then(|b| small.changed(b));
                if let Some(changed) = changed {
                    let changed = crate::web::percent(changed);
                    look.text.push_str(&format!(
                        "\nSince the last look, {changed} of the picture changed."
                    ));
                }
                if std::mem::take(&mut self.may_ignore) && changed == Some(0.0) {
                    look.text.push_str(
                        "\nSome programs ignore steps from the background. If something should have \
                         happened, take the step again with real set to true.",
                    );
                }
                self.before = Some(small.clone());
                look.picture = Some(small);
                let shown = with_image.then_some(&mut picture);
                if let Some(clicks) = self.clicks.show(shown, changed) {
                    look.text.push('\n');
                    look.text.push_str(&clicks);
                }
                if with_image {
                    look.image = Some(ImageData {
                        media_type: "image/png".into(),
                        data: BASE64_STANDARD.encode(picture.to_png()?),
                    });
                }
            }
        }
        if let Some(printed) = self.take_printed() {
            look.messages.push(format!("printed: {printed}"));
        }
        Ok(look)
    }
}
