use std::{
	cmp::{Ordering, Reverse},
	collections::BinaryHeap,
	future::Future,
	pin::Pin,
	str::FromStr,
	sync::Arc,
};

use chrono::{DateTime, Utc};
use cron::Schedule;
use thiserror::Error;

type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
type TaskAction = Arc<dyn Fn() -> BoxFuture<()> + Send + Sync>;

struct Task {
	next_run: DateTime<Utc>,
	id: u64,
	schedule: Schedule,
	action: TaskAction,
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
	heap: BinaryHeap<Reverse<Task>>,
	next_id: u64,
}

impl SchedulerService {
	pub fn new() -> SchedulerService {
		SchedulerService {
			heap: BinaryHeap::new(),
			next_id: 0,
		}

		// TODO: Create thread that reads from heap, waits until next run time, and executes task (maybe in another thread?)
	}

	pub fn queue_task(&mut self, mut task: Task) {
		let next_run = task.schedule.upcoming(Utc).take(1).next();

		if next_run.is_none() {
			return;
		}

		let next_run = next_run.unwrap();
		task.next_run = next_run;

		self.heap.push(Reverse(task))
	}

	pub fn create_task(
		&mut self,
		cron_string: &str,
		action: TaskAction,
	) -> Result<(), SchedulerError> {
		let cron_schedule = Schedule::from_str(cron_string)
			.map_err(|err| SchedulerError::InvalidCronString(err))?;

		let task = Task {
			id: self.next_id,
			schedule: cron_schedule,
			next_run: DateTime::UNIX_EPOCH,
			action,
		};

		self.queue_task(task);

		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	// TODO: Write tests
}
