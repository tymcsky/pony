Write queue.js, which exports the class `Queue`. It runs jobs, which are async functions, a few at a time.

- `new Queue({ limit })` runs at most `limit` jobs at once.
- `add(job, options)` adds a job and returns a promise with its result. The job is called with an `AbortSignal`. A job never starts before `add` has returned.
- `options.priority`: a waiting job with a higher number starts first. Jobs with the same one start in the order in which they were added. The default is 0.
- `options.retries`: how often a job that fails is tried again. The default is 0. A job keeps its place among the running ones while it tries again. When no try is left, the promise fails with the last error.
- `options.delay`: how many milliseconds to wait before the first new try. Each later wait is twice as long. The default is 0.
- `options.timeout`: how many milliseconds one try can take. After that, the signal of that try is aborted, and the try has failed with a `TimeoutError`, which queue.js exports too, even if the job does not react to the signal. Each try has its own signal.
- `options.signal`: when it is aborted, a waiting job is never started, and a running one gets its own signal aborted and is not tried again, also if it waits for its next try. The promise fails at once with the reason of the signal, and the place is free for the next job.
- `pause()` lets no more jobs start, and running ones go on. `resume()` ends that.
- `idle()` returns a promise that ends when no job runs or waits. If there is none now, it ends at once.
- `size` is how many jobs wait, and `running` is how many run.
- No timer and no listener on `options.signal` is left behind when a job has ended.
