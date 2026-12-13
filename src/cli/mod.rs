mod args;
mod glob;
mod jobs;
mod pipeline;
mod show;

pub use args::Args;

use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

pub fn run(args: Args) -> ExitCode {
	match dispatch(args) {
		Ok(true) => ExitCode::SUCCESS,
		Ok(false) => ExitCode::FAILURE,
		Err(message) => {
			eprintln!("ffmpreg: {message}");
			ExitCode::FAILURE
		}
	}
}

/// Returns `Ok(true)` when every file succeeded.
fn dispatch(args: Args) -> Result<bool, String> {
	let inputs = jobs::expand_inputs(&args.input)?;

	if args.show {
		return show_all(&inputs, args.json);
	}

	let output = args.output.as_deref().ok_or("missing -o/--output")?;
	let jobs = jobs::plan(&inputs, output)?;
	Ok(transcode_all(&jobs, &args))
}

fn show_all(inputs: &[String], json: bool) -> Result<bool, String> {
	let mut all_ok = true;
	for (index, input) in inputs.iter().enumerate() {
		if inputs.len() > 1 && !json {
			if index > 0 {
				show::emit("");
			}
			show::emit(&format!("== {input} =="));
		}
		if let Err(message) = show::show(input, json) {
			eprintln!("ffmpreg: {input}: {message}");
			all_ok = false;
		}
	}
	Ok(all_ok)
}

fn transcode_all(jobs: &[jobs::Job], args: &Args) -> bool {
	let workers = args
		.jobs
		.unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1))
		.clamp(1, jobs.len().max(1));

	let options = pipeline::Options {
		specs: &args.apply,
		codec: args.codec.as_deref(),
		rate: args.rate,
		channels: args.channels,
	};
	let next = AtomicUsize::new(0);
	let failures = Mutex::new(0usize);

	std::thread::scope(|scope| {
		for _ in 0..workers {
			scope.spawn(|| {
				loop {
					let index = next.fetch_add(1, Ordering::Relaxed);
					let Some(job) = jobs.get(index) else { break };
					match pipeline::transcode(job, options) {
						Ok(()) => println!("{} -> {}", job.input, job.output.display()),
						Err(message) => {
							eprintln!("ffmpreg: {}: {message}", job.input);
							*failures.lock().unwrap_or_else(|e| e.into_inner()) += 1;
						}
					}
				}
			});
		}
	});

	let failed = *failures.lock().unwrap_or_else(|e| e.into_inner());
	if jobs.len() > 1 {
		eprintln!("ffmpreg: {} succeeded, {} failed", jobs.len() - failed, failed);
	}
	failed == 0
}
