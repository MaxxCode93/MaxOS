use std::sync::atomic::{AtomicU32, Ordering};

use maxos_llm::par::{Pool, Waiter};

struct Yield;

impl Waiter for Yield {
    fn wait(&self, _: &AtomicU32, _: u32) {
        std::thread::yield_now();
    }
    fn wake_all(&self, _: &AtomicU32) {}
}

static POOL: Pool = Pool::new(&Yield);

#[test]
fn every_part_runs_exactly_once() {
    for _ in 0..3 {
        POOL.add_worker();
        std::thread::spawn(|| POOL.worker());
    }
    for round in 0..500 {
        let hits: Vec<AtomicU32> = (0..round % 37).map(|_| AtomicU32::new(0)).collect();
        POOL.run(hits.len(), &|i| {
            hits[i].fetch_add(1, Ordering::Relaxed);
        });
        assert!(hits.iter().all(|h| h.load(Ordering::Relaxed) == 1), "round {round}");
    }
}
