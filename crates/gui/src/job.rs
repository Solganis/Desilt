//! Work on a thread of its own, asked about by the window while it keeps drawing.

use std::cell::RefCell;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;

use eframe::egui;

/// Asks for a repaint when the worker ends, also when it ends by a panic.
struct Wake(egui::Context);

impl Drop for Wake {
    fn drop(&mut self) {
        self.0.request_repaint();
    }
}

#[derive(Debug)]
pub struct Job<T> {
    result: Receiver<T>,
    /// What `wait` took, kept for the `poll` after it.
    waited: RefCell<Option<T>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Poll<T> {
    Running,
    Done(T),
    /// The worker ended without a result.
    Died,
}

impl<T: Send + 'static> Job<T> {
    pub fn start(context: egui::Context, work: impl FnOnce() -> T + Send + 'static) -> Self {
        let (sender, receiver) = mpsc::channel();
        let language = crate::locale::current();
        thread::spawn(move || {
            crate::locale::set(language);
            let _wake = Wake(context);
            deliver(sender, work);
        });
        Self {
            result: receiver,
            waited: RefCell::new(None),
        }
    }

    /// Waits for the worker to end, however it does. The `poll` after it gives the result.
    pub fn wait(&self) {
        let mut waited = self.waited.borrow_mut();
        if waited.is_none() {
            *waited = self.result.recv().ok();
        }
    }

    pub fn poll(&self) -> Poll<T> {
        if let Some(result) = self.waited.take() {
            return Poll::Done(result);
        }
        match self.result.try_recv() {
            Ok(result) => Poll::Done(result),
            Err(TryRecvError::Empty) => Poll::Running,
            Err(TryRecvError::Disconnected) => Poll::Died,
        }
    }
}

/// Owns the sender, so that it is gone before the caller asks for a repaint, also in a panic.
fn deliver<T>(sender: Sender<T>, work: impl FnOnce() -> T) {
    sender.send(work()).ok();
    drop(sender);
}

#[cfg(test)]
mod tests {
    use std::mem;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::*;

    const PATIENCE: Duration = Duration::from_secs(10);

    /// What the repaint a worker asks for finds when it asks the job there and then.
    fn found_at_the_repaint(work: impl FnOnce() -> u8 + Send + 'static) -> Vec<Poll<u8>> {
        let held: Arc<Mutex<Option<Job<u8>>>> = Arc::default();
        let found: Arc<Mutex<Vec<Poll<u8>>>> = Arc::default();
        let (asked, noted) = (Arc::clone(&held), Arc::clone(&found));
        let context = egui::Context::default();
        context.set_request_repaint_callback(move |_| {
            let polled = asked.lock().unwrap().as_ref().map(Job::poll);
            noted.lock().unwrap().extend(polled);
        });
        let (go, gone) = mpsc::channel::<()>();
        let job = Job::start(context, move || {
            gone.recv().unwrap();
            work()
        });
        *held.lock().unwrap() = Some(job);
        go.send(()).unwrap();
        let deadline = Instant::now() + PATIENCE;
        loop {
            thread::yield_now();
            let polled = mem::take(&mut *found.lock().unwrap());
            if !polled.is_empty() || Instant::now() >= deadline {
                return polled;
            }
        }
    }

    #[test]
    fn job_is_running_until_its_work_is_done_on_another_thread() {
        let (release, released) = mpsc::channel::<()>();
        let (report, reported) = mpsc::channel();

        let job = Job::start(egui::Context::default(), move || {
            report.send(thread::current().id()).unwrap();
            released.recv().unwrap();
            7
        });
        let worker = reported.recv_timeout(PATIENCE).unwrap();
        let while_working = job.poll();
        release.send(()).unwrap();

        assert_ne!(worker, thread::current().id());
        assert_eq!(while_working, Poll::Running);
    }

    #[test]
    fn repaint_a_worker_asks_for_finds_its_result() {
        assert_eq!(found_at_the_repaint(|| 7), [Poll::Done(7)]);
    }

    #[test]
    fn repaint_a_dying_worker_asks_for_finds_it_gone_already() {
        let dying = || panic!("the worker of this test dies on purpose");

        assert_eq!(found_at_the_repaint(dying), [Poll::Died]);
    }

    #[test]
    fn result_that_was_waited_for_is_given_to_the_next_poll_however_often_it_was_waited_for() {
        let job = Job::start(egui::Context::default(), || 7);

        job.wait();
        job.wait();

        assert_eq!(job.poll(), Poll::Done(7));
    }
}
