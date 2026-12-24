use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::{self, Builder};

/// Does the work for each item, on as many threads as the machine runs at once, and gives the results in the items' order. If the
/// system gives fewer threads, those that there are do it all. Each has a state of its own, which `start` makes.
pub(crate) fn in_parallel<T: Sync, S, R: Send>(
    items: &[T],
    start: impl Fn() -> S + Sync,
    work: impl Fn(&mut S, &T) -> R + Sync,
) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    let take_items = || {
        let mut state = start();
        let mut own = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= items.len() {
                break;
            }
            own.push((i, work(&mut state, &items[i])));
        }
        results.lock().unwrap().append(&mut own);
    };
    let threads = thread::available_parallelism().map_or(1, |count| count.get()).min(items.len());
    thread::scope(|scope| {
        for _ in 1..threads {
            if Builder::new().spawn_scoped(scope, take_items).is_err() {
                break;
            }
        }
        take_items();
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(i, _)| *i);
    results.into_iter().map(|(_, result)| result).collect()
}
