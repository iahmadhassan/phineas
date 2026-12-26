//! Choosing how many threads the model uses.

use std::num::NonZeroUsize;

/// Read by both rayon and candle when they first need threads.
const VARIABLE: &str = "RAYON_NUM_THREADS";

/// Set the number of threads and return it.
///
/// In order, this uses `requested`, the `RAYON_NUM_THREADS` variable, or one
/// thread per physical core.
///
/// Call this before anything else that might start a thread.
pub fn set(requested: Option<NonZeroUsize>) -> usize {
    let threads = requested
        .or_else(|| std::env::var(VARIABLE).ok()?.parse().ok())
        .map_or_else(one_per_core, NonZeroUsize::get);
    #[expect(
        unsafe_code,
        reason = "candle takes its thread count for matrix multiplication only from this variable"
    )]
    // SAFETY: changing the environment is unsound only while another thread may
    // read it. This runs at the start of a command, before any thread exists.
    unsafe {
        std::env::set_var(VARIABLE, threads.to_string());
    }
    threads
}

/// Physical cores, or fewer if this process is only allowed to use fewer.
fn one_per_core() -> usize {
    let allowed = std::thread::available_parallelism().map_or(usize::MAX, NonZeroUsize::get);
    num_cpus::get_physical().min(allowed).max(1)
}
