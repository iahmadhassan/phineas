# The page of `phineas view`

TypeScript and [three.js](https://threejs.org). The built page is in `../page`, which is in
git, so only people who change it need Node (22.18 or newer).

    npm ci
    npm run check      # types, and tests of the logic
    npm run build      # writes ../page
    cargo build --release

Commit `../page` together with the source. A Rust test fails if you forget to build, and CI
builds the page again and fails if the result differs in any way.

| File | Job |
| --- | --- |
| `src/app.ts` | State and controls |
| `src/words.ts`, `src/evidence.ts`, `src/guide.ts` | Names of the values, the experiment, the short guide |
| `src/stack.ts`, `src/shaders.ts` | The 3D view |
| `src/heatmap.ts` | The flat map, without WebGL |
| `src/scale.ts` | Colour ranges, and the colours themselves |
| `src/strongest.ts` | Finding the strongest of many neurons |
| `src/grid.ts`, `src/format.ts`, `src/data.ts`, `src/dom.ts` | Places, numbers, loading and elements |

## Checks in a real browser

CI does not run these. They use the Chrome on your computer. The first one needs a scan of
Qwen2.5-0.5B with `tools/reference/prompts.jsonl`.

    npm run browser -- ../../../target/release/phineas <scan folder> \
      ../../../tools/reference/prompts.jsonl <folder for screenshots>
    npm run speed -- ../../../target/release/phineas <scan folder>

The first compares values, colours and percentages on the page with the file, and uses
every control. It also checks that no label covers a neuron, that all text has enough
contrast, and that nothing is cut off at three sizes of window. It takes a few minutes. The
second measures the frame rate, also with 500,000 made-up neurons. On a laptop with two
graphics chips, Chrome normally uses the slower one. For the NVIDIA one on Linux:

    __NV_PRIME_RENDER_OFFLOAD=1 __GLX_VENDOR_LIBRARY_NAME=nvidia \
      npm run speed -- ../../../target/release/phineas <scan folder> --ozone-platform=x11 --use-angle=gl

Read [docs/UI_PRINCIPLES.md](../../../docs/UI_PRINCIPLES.md) before you change how something
looks.
