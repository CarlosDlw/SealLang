# Command performance fixture

This self-contained Seal project exercises `seal check`, `seal build`, and
`seal test` with a small library, one unit test, eight automatic integration
test files, and a noisy test that writes more than 64 KiB. It is copied to a
scratch directory by `scripts/command-bench.py`; builds must not run inside the
repository fixture itself.

Run the repeatable matrix from the repository root:

```console
$ cargo build --release --bin seal
$ python3 scripts/command-bench.py --repeats 1
```

The script records wall time, CPU time, and peak RSS for `check`, `build`, and
`test` with jobs `1`, `2`, and `4` in `uncached`, `cold`, and `warm` modes. It
also checks memory budgets, no target output from `check`, grouped and explicit
test selection, filters/retries/timeouts, cache prune/stats/verify, and clean.
The default scratch directory is `target/tmp/command-bench`; the JSON report is
`target/tmp/command-bench.json`. Use `--repeats 3` for median measurements on a
quiet host.
