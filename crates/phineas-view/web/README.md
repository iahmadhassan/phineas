# The page of `phineas view`

TypeScript and [three.js](https://threejs.org). The built page is in `../page`, which is in
git, so only people who change it need Node (22.18 or newer).

    npm ci
    npm run check      # types, and tests of the logic
    npm run build      # writes ../page
    cargo build --release

Commit `../page` together with the source. A Rust test fails if they do not match.

| File | Job |
| --- | --- |
| `src/app.ts` | State, controls and words |
| `src/stack.ts`, `src/shaders.ts` | The 3D view |
| `src/heatmap.ts` | The flat map, without WebGL |
| `src/scale.ts` | Colour ranges, and the colours themselves |
| `src/strongest.ts` | Finding the strongest of many neurons |
| `src/grid.ts`, `src/format.ts`, `src/data.ts` | Places, numbers and loading |

## Checks in a real browser

CI does not run these. They use the Chrome on your computer. The first one needs a scan of
Qwen2.5-0.5B with `tools/reference/prompts.jsonl`.

    npm run browser -- ../../../target/release/phineas <scan folder> <folder for screenshots>
    npm run speed -- ../../../target/release/phineas <scan folder>

The first compares values and colours on the page with the file, and uses every control. The
second measures the frame rate, also with 500,000 made-up neurons. On a laptop with two
graphics chips, Chrome normally uses the slower one. For the NVIDIA one on Linux:

    __NV_PRIME_RENDER_OFFLOAD=1 __GLX_VENDOR_LIBRARY_NAME=nvidia \
      npm run speed -- ../../../target/release/phineas <scan folder> --ozone-platform=x11 --use-angle=gl

Read [docs/UI_PRINCIPLES.md](../../../docs/UI_PRINCIPLES.md) before you change how something
looks.
