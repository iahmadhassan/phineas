# phineas

A Rust tool that shows what different neurons inside an open-source LLM do, and
tests it by switching them off. The first model is `Qwen/Qwen2.5-0.5B` on CPU
(24 layers x 4,864 MLP neurons = 116,736). A browser-based 3D view comes later.

Outside developers will rely on this project, so quality matters from day one.

## Rules

1. **Commit or push only when the user asks in that message.** Use the user's git
   identity as the only author. Never add Claude as co-author or any 'Generated
   with' line.
2. **Every ablation is compared with random ablations of the same size.**
3. **Never tune on held-out test prompts.**
4. **Report negative results plainly.**
5. **Use fixed random seeds, and save results as JSON.**
6. **No UI work until the ablation experiment has a result.**
7. **Run formatting, clippy and tests before saying work is ready:**

       cargo fmt --all --check
       cargo clippy --workspace --all-targets --locked -- -D warnings
       cargo test --workspace --locked

## Code

- `crates/phineas-core` is the library. It must never depend on the CLI or UI.
- `crates/phineas-cli` builds the `phineas` binary.
- Library code uses typed errors, has doc comments on public items and never
  calls `unwrap()`.

## Docs

- `docs/METHODS.md` defines how experiments are run. Read it before touching
  recording, ablation or statistics. Items marked "open" are the user's to
  decide.
- `docs/DESIGN.md` covers architecture, and `docs/UI_PRINCIPLES.md` the later UI.
- Never describe a planned feature as finished.
