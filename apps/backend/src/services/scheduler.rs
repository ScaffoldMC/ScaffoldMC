use std::{
	cmp::{Ordering, Reverse},
	collections::BinaryHeap,
	future::Future,
	pin::Pin,
	str::FromStr,
	sync::{
		atomic::{AtomicU64, Ordering as AtomicOrdering},
		Arc, Mutex,
	},
};

use chrono::{DateTime, Utc};
use cron::Schedule;
use thiserror::Error;
use tokio::sync::Notify;
use tracing::{instrument, Instrument};

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
pub type TaskAction = Arc<dyn Fn() -> BoxFuture<()> + Send + Sync>;

struct Task {
	pub next_run: DateTime<Utc>,
	pub id: u64,
	pub schedule: Schedule,
	pub action: TaskAction,
}

impl PartialEq for Task {
	fn eq(&self, other: &Self) -> bool {
		self.id == other.id
	}
}

impl Eq for Task {}

impl Ord for Task {
	fn cmp(&self, other: &Self) -> Ordering {
		self.next_run
			.cmp(&other.next_run)
			.then_with(|| self.id.cmp(&other.id))
	}
}

impl PartialOrd for Task {
	fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
		Some(self.cmp(other))
	}
}

#[derive(Error, Debug)]
pub enum SchedulerError {
	#[error("Invalid cron string: {0}")]
	InvalidCronString(cron::error::Error),
}

pub struct SchedulerService {
	heap: Arc<Mutex<BinaryHeap<Reverse<Task>>>>,
	next_id: AtomicU64,
	notify: Arc<Notify>,
}

impl SchedulerService {
	/// Creates the SchedulerService
	#[instrument(name = "SchedulerService.Startup", skip_all)]
	pub fn new() -> SchedulerService {
		let heap = Arc::new(Mutex::new(BinaryHeap::new()));
		let notify = Arc::new(Notify::new());
		let service = SchedulerService {
			heap: Arc::clone(&heap),
			next_id: AtomicU64::new(0),
			notify: Arc::clone(&notify),
		};

		Self::task_watcher(heap, notify);

		service
	}

	/// Spawns the thread to watch for ready tasks, run action
	fn task_watcher(heap: Arc<Mutex<BinaryHeap<Reverse<Task>>>>, notify: Arc<Notify>) {
		let watcher = async move {
			loop {
				let notified = notify.notified();
				let task = heap
					.lock()
					.expect("Scheduler heap mutex should not be poisoned")
					.pop()
					.map(|Reverse(task)| task);

				// If no tasks in queue, wait for notification to continue
				let Some(task) = task else {
					notified.await;
					continue;
				};

				// Wait for next task in queue to be eligible to run (or continue if past wait time)
				let wait_duration = (task.next_run - Utc::now()).to_std();
				if let Ok(wait_duration) = wait_duration {
					tracing::debug!("Waiting {:?} for task {} to run", wait_duration, task.id);

					tokio::select! {
						() = tokio::time::sleep(wait_duration) => {}

						// If the action queue changes and we're waiting on a task, requeue the task and reset loop
						() = notify.notified() => {
							heap
								.lock()
								.expect("Scheduler heap mutex should not be poisoned")
								.push(Reverse(task));
							continue;
						}
					}
				}

				// Run action in seperate thread
				let action = Arc::clone(&task.action);
				let action_closure = async move {
					action().await;
				};
				tracing::debug!("Running task {}", task.id);
				tokio::spawn(
					action_closure
						.instrument(tracing::info_span!("ScheduledTask", task_id = task.id)),
				);

				// Requeue task if there is a next run
				let next_run = task.schedule.upcoming(Utc).take(1).next();
				if let Some(next_run) = next_run {
					tracing::debug!("Requeuing task {}", task.id);
					let mut next_task = task;
					next_task.next_run = next_run;
					heap.lock()
						.expect("Scheduler heap mutex should not be poisoned")
						.push(Reverse(next_task));
				}
			}
		};

		tracing::info!("Spawning task watcher");
		tokio::spawn(watcher.instrument(tracing::info_span!(parent: None, "TaskWatcher")));
	}

	/// Create a new task
	#[instrument(name = "SchedulerService.Create", skip_all)]
	pub fn create_task(&self, cron_string: &str, action: TaskAction) -> Result<(), SchedulerError> {
		let cron_schedule = Schedule::from_str(cron_string)
			.map_err(|err| SchedulerError::InvalidCronString(err))?;

		let next_run = cron_schedule.upcoming(Utc).take(1).next();

		if let Some(next_run) = next_run {
			let task = Task {
				id: self.next_id.fetch_add(1, AtomicOrdering::Relaxed),
				schedule: cron_schedule,
				next_run,
				action,
			};

			tracing::debug!("Creating task with id {}", task.id);

			self.heap
				.lock()
				.expect("Scheduler heap mutex should not be poisoned")
				.push(Reverse(task));
			self.notify.notify_one();
		}

		Ok(())
	}
}
