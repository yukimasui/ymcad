//! 図形ごとの計算を、いくつかのスレッドで手分けする。

use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

/// 1 度に受け持つ図形の数。これより少なければ手分けしない（スレッドを起こすほうが高くつく）。
pub const CHUNK: usize = 2_000;
/// 手分けする数の上限。
const MAX_THREADS: usize = 8;

/// `count` 個を続き番号で区切り、区切りごとの `work` の答えを、番号の順に返す。
///
/// すべて終わってから返るので、計算している間に図面は変わらない。
pub fn in_chunks<T: Send>(count: usize, work: impl Fn(Range<usize>) -> T + Sync) -> Vec<T> {
    in_chunks_of(CHUNK, count, work)
}

/// [`in_chunks`] の、1 度に受け持つ数を決めるもの。1 つずつが重いときは、少なくする。
pub fn in_chunks_of<T: Send>(
    chunk: usize,
    count: usize,
    work: impl Fn(Range<usize>) -> T + Sync,
) -> Vec<T> {
    let chunks = count.div_ceil(chunk);
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let threads = cores.min(MAX_THREADS).min(chunks);
    if threads <= 1 {
        return vec![work(0..count)];
    }
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::with_capacity(chunks));
    let work = || loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        if i >= chunks {
            return;
        }
        let answer = work(i * chunk..count.min((i + 1) * chunk));
        let mut done = done.lock().unwrap_or_else(PoisonError::into_inner);
        done.push((i, answer));
    };
    std::thread::scope(|scope| {
        for _ in 1..threads {
            scope.spawn(work);
        }
        work();
    });
    let mut done = done.into_inner().unwrap_or_else(PoisonError::into_inner);
    done.sort_unstable_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, answer)| answer).collect()
}

#[cfg(test)]
mod tests {
    use super::{in_chunks, CHUNK};

    #[test]
    fn answers_come_back_in_order_without_gaps() {
        for count in [0, 1, CHUNK, CHUNK + 1, 5 * CHUNK, 7 * CHUNK + 3] {
            let ranges = in_chunks(count, |range| range);
            let all: Vec<usize> = ranges.into_iter().flatten().collect();
            assert!(all.into_iter().eq(0..count), "{count}");
        }
    }
}
