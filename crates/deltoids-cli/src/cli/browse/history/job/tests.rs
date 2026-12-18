use std::time::{Duration, Instant};

use super::{Job, Outcome};

/// The result of `job`, polled until it comes, for five seconds at most.
fn wait(job: &Job) -> Outcome {
    let start = Instant::now();
    loop {
        if let Some(outcome) = job.poll() {
            return outcome;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "no result");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_worker_that_stops_with_no_result_gives_an_error() {
    let job = Job::start(|| panic!("the worker stops"));

    assert_eq!(wait(&job), Err("The action stopped with no result".into()));
}
