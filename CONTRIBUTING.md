# Contributing

phineas is an early experiment, so please open an issue before starting anything
large.

## Setup

You need Rust 1.95 or newer. From the repository root:

    cargo build --workspace

## Before you open a pull request

Run the same checks as CI:

    cargo fmt --all --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo test --workspace --locked

CI also runs the tests on Rust 1.95, the oldest version we support. The tests use
a tiny random model and need no download.

If you change how the model runs, also compare it with the real reference, as
described in [tools/reference](tools/reference/README.md). CI has no GPU, so if you have an
NVIDIA one, run `tools/check_gpu.sh` too. See [docs/GPU.md](docs/GPU.md).

The page of `phineas view` is written in TypeScript. Only if you change it do you need Node.
See [crates/phineas-view/web](crates/phineas-view/web/README.md).

## Code

- `phineas-core` must never depend on the CLI or the UI.
- Use typed errors in the library, not `unwrap()`.
- Document public items.
- Add a test for each behaviour you change.
- Add a line to `CHANGELOG.md` if users will notice the change.

## Experiments

Follow [docs/METHODS.md](docs/METHODS.md). In particular:

- Compare every ablation with random ablations of the same size.
- Never tune on the held-out prompts.
- Fix the random seed and save results as JSON.
- Report negative results. They are as welcome as positive ones.

Do not commit model weights or large result files.

## Licence

Unless you say otherwise, any contribution you submit is dual licensed under
MIT and Apache-2.0, as described in the README, with no extra terms.
