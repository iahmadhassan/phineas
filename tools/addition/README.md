# Two-digit addition experiment

The question, the measures and the pass marks are in
[docs/METHODS.md](../../docs/METHODS.md#first-experiment-two-digit-addition). This
page only says how to run it.

## 1. Make the prompts

You need [uv](https://docs.astral.sh/uv/). The first run downloads the tokenizer and
WikiText-2 (a few MB), both at fixed commits.

    cd tools/addition
    uv run --managed-python --locked make_prompts.py

The questions go to `results/addition/prompts/`, which is in git. The ordinary text goes
to `results/raw/addition/prompts/`, which is not, because it comes from Wikipedia through
[WikiText-2](https://huggingface.co/datasets/Salesforce/wikitext) and has its own
licence. The dataset's metadata says CC BY-SA 3.0 and GFDL, and its description says
CC BY-SA 4.0. The seed is fixed, so everyone gets the same files, and the runner refuses
any file whose SHA-256 is not in `results/addition/prompts.json`.

## 2. Check the code

Make the reference data as described in [tools/reference](../reference/README.md), then
from the repository root:

    cargo build --release -p phineas-core --examples
    RAYON_NUM_THREADS=8 target/release/examples/compare_ablation

## 3. Run the steps

    RAYON_NUM_THREADS=1 target/release/examples/addition baseline
    RAYON_NUM_THREADS=8 target/release/examples/addition map
    RAYON_NUM_THREADS=1 target/release/examples/addition estimate
    RAYON_NUM_THREADS=1 target/release/examples/addition validate
    RAYON_NUM_THREADS=1 target/release/examples/addition choose
    RAYON_NUM_THREADS=1 target/release/examples/addition inspect
    RAYON_NUM_THREADS=8 target/release/examples/addition secondary

These run on the CPU, like the published result. An experiment must stay on one device, so
a step refuses to go on from results that another device made. To run a new one on a GPU,
use a build with `--features cuda`, add `--device cuda` to every step that runs the model,
and start in a copy of the repository without the old `baseline.json`, `map.json` and later
results in `results/addition/`.

`validate` can be stopped and started again with the same build. It skips what is already
done. Once `choose` has picked a setting, running `validate` and `choose` again adds zero
ablation for it. `inspect` shows what the model says instead of the right answer, and
decides nothing. `secondary` fixes the two checks that were added after validation.

## 4. The held-out run

Rehearse first. This runs the same code on validation prompts, with 2 random sets of each
kind. Copy the program, so that a later build cannot replace it:

    cp target/release/examples/addition results/raw/addition/addition-held-out-program
    tools/addition/in_background.sh rehearse formats
    RAYON_NUM_THREADS=1 target/release/examples/addition score rehearsal

Then the real run. It refuses to start with a program that was not rehearsed.

    tools/addition/in_background.sh held-out formats
    tail -n 1 results/raw/addition/held-out.log
    RAYON_NUM_THREADS=1 results/raw/addition/addition-held-out-program score

`formats` adds the secondary formats. The log shows how much is done and never a score.

**It starts once.** If it is cut off, the same command goes on after the last saved
condition. It never starts over: it refuses if it is finished, if saved results are
missing, or if the program or its inputs changed. So until it ends, keep
`results/raw/addition/rehearsal/` and do not replace `addition-held-out-program`: another
build cannot go on with the run. The rehearsal follows the same rules. Before the held-out
run, remove `results/raw/addition/rehearsal/` to rehearse again.
`compare_runs.py --identical` checks that two results files are the same, for example a
rehearsal that was cut off and one that was not.

For other steps on Linux, keep a mistake from using all memory by putting this in front:

    systemd-run --user --scope -q -p MemoryMax=9G -p MemorySwapMax=0

## 5. The figure

    python3 tools/addition/plot_held_out.py

The list of the chosen 117 and the numbers that `phineas view` shows with it:

    python3 tools/addition/export_view.py

This draws `results/addition/held-out.json` for the main README, in a light and a dark
version. It needs only Python and works out nothing new.

## Files

| File | What it holds | In git |
| --- | --- | --- |
| `results/addition/*.json` | Prompt hashes, baselines, chosen sets, analysis | Yes |
| `results/addition/prompts/` | Every question, but not the ordinary text | Yes |
| `docs/images/` | The figure in the main README | Yes |
| `results/raw/addition/` | Ordinary text, neuron scores, the result of every condition | No |
