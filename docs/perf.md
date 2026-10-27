# Performance baselines

## CPU-bound capture step (criterion)

```
cargo bench -p worklens-core --bench capture
```

The images are generated in the bench setup (a deterministic 1280x800 gradient, scaled to 60 % and JPEG encoded);
no fixture files. Functions benched are the real `capture::dhash::compute_dhash` and `dhash_jpeg`.

Measured on aarch64, Oryon (8 CPUs), `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, release profile. Criterion's
`[low median high]` is shown as the middle estimate.

| Bench                    | What                                          | Time     |
| ------------------------ | --------------------------------------------- | -------- |
| `dhash_1280x800`         | `compute_dhash` on a decoded 1280x800 image   | 2.67 ms  |
| `jpeg_decode_60pct`      | decode of the 768x480 JPEG                    | 1.25 ms  |
| `decode_and_dhash_60pct` | `dhash_jpeg`: decode, then hash (the real job) | 2.25 ms |

Re-measure after touching the hash or the `image` version; numbers move with the CPU governor (the machine above
scaled at about 54 % during the run, so the numbers recorded here are pessimistic: a run at full clock speed should be faster).

## Capture, batch and pass 2 from the logs

The app writes one timing line per operation to `$XDG_DATA_HOME/worklens/logs/worklens-YYYY-MM-DD.json`
(target `worklens::perf`, level info). The fields are `span` and `elapsed_ms` (wall time, fractional milliseconds),
and `ok` (true, or false when the operation failed), inside the usual `fields` object. No title, URL or frame content is on these lines.

| `span`       | Measures                                                                |
| ------------ | ----------------------------------------------------------------------- |
| `capture`    | one frame, failed captures included (`ok=false`): platform capture, JPEG decode and dHash           |
| `batch_send` | one pass-1 batch send, including retries and backoff                    |
| `pass2`      | one pass-2 run, including retries and fallback models (not cancelled)   |

```
worklens logs stats --days 7              # the default log directory
worklens logs stats --days 7 --dir PATH   # another directory
```

It prints the count, the ok and failed counts, and the p50, p95 and p99 (nearest rank, milliseconds) per span name over the log files of the
last N days (today counted; the app keeps 7 files). The percentiles are over all samples, failed ones included (a failed capture is usually the slow one, so leaving it out would flatter the numbers). Lines that are not `worklens::perf` timing lines or are malformed are skipped, a line that is not valid UTF-8 loses only itself, and files that cannot be read are listed at the end of the output. `--days` is 1 to 3650.
The first-week p99s go in this file once real logs exist.
