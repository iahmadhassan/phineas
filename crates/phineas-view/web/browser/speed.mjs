// Measures how fast the page draws while the view is turned with the mouse.
//
//   npm run speed -- <phineas program> <scan folder> [options for Chrome]
//
// It opens windows, because a hidden page can be drawn in another way. The frame rate
// cannot be higher than the screen's. "ms to draw" shows how much time is left over.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { open, random, serve, writeScan } from "./common.mjs";

const [program, folder, ...args] = process.argv.slice(2);
if (!folder) throw new Error("usage: npm run speed -- <phineas program> <scan folder>");

const temporary = mkdtempSync(join(tmpdir(), "phineas-view-"));
const next = random(5);
writeScan(temporary, { layers: 50, neurons: 10_000, prompts: 1, value: () => (next() - 0.5) * next() ** 6 });

const median = (list) => [...list].sort((a, b) => a - b)[Math.floor(list.length / 2)];

/** Turn the view a little in every frame. If `wait`, also time each drawing until the
    graphics chip has finished it, which slows the page down, so it is a separate run. */
async function measure(page, seconds, wait) {
  const { frames, drawn, calls, work } = await page.evaluate(
    async ([seconds, wait]) => {
      const canvas = document.getElementById("stack");
      const gl = canvas.getContext("webgl2");
      const original = gl.drawElementsInstanced;
      let calls = 0;
      let work = 0;
      let drawn = 0;
      const pixel = new Uint8Array(4);
      gl.drawElementsInstanced = function (...all) {
        calls++;
        const start = performance.now();
        original.apply(gl, all);
        if (wait) gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel); // Waits for it.
        work += performance.now() - start;
      };
      canvas.setPointerCapture = canvas.releasePointerCapture = () => {}; // This pointer is not real.
      const box = canvas.getBoundingClientRect();
      const point = (type, i) =>
        canvas.dispatchEvent(
          new PointerEvent(type, {
            bubbles: true,
            pointerId: 77,
            pointerType: "mouse",
            button: type === "pointermove" ? -1 : 0,
            buttons: type === "pointerup" ? 0 : 1,
            clientX: box.x + box.width / 2 + 250 * Math.sin(i / 60),
            clientY: box.y + box.height / 2 + 60 * Math.sin(i / 37),
          }),
        );
      point("pointerdown", 0);
      const frames = [];
      const end = performance.now() + 1000 * seconds;
      for (let i = 1; performance.now() < end; i++) {
        const before = calls;
        frames.push(await new Promise(requestAnimationFrame));
        point("pointermove", i);
        if (calls > before) drawn++;
      }
      point("pointerup", 0);
      delete gl.drawElementsInstanced;
      return { frames, drawn, calls, work };
    },
    [seconds, wait],
  );
  const gaps = frames.slice(1).map((t, i) => t - frames[i]).slice(10);
  const slowest = [...gaps].sort((a, b) => b - a)[Math.floor(gaps.length / 100)];
  return {
    fps: (1000 * gaps.length) / gaps.reduce((a, b) => a + b, 0),
    middle: median(gaps),
    slowest,
    drawn: drawn / frames.length,
    calls: calls / drawn,
    work: work / drawn,
  };
}

console.log("neurons   view       frames/s   median ms   slowest 1% ms   frames that drew   draw calls   ms to draw");
for (const [name, where] of [["116,736", folder], ["500,000", temporary]]) {
  const server = await serve(program, where);
  const { browser, page } = await open(server.url, { headless: false, width: 1880, height: 940, args });
  await page.waitForSelector("#legend-title:not(:empty)");
  if (where === folder) {
    console.log(
      await page.evaluate(() => {
        const gl = document.getElementById("stack").getContext("webgl2");
        const chip = gl.getParameter(gl.getExtension("WEBGL_debug_renderer_info").UNMASKED_RENDERER_WEBGL);
        return `${chip}, view of ${gl.drawingBufferWidth} x ${gl.drawingBufferHeight} pixels`;
      }),
    );
  }
  for (const view of ["all", "close up"]) {
    if (view === "close up") {
      // Many sheets fill the whole view, which is the most work.
      const box = await page.locator("#stack").boundingBox();
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      for (let i = 0; i < 12; i++) await page.mouse.wheel(0, -200);
      await page.waitForTimeout(700);
      await page.screenshot({ path: `${temporary}/close-up-${name}.png` });
    }
    const free = await measure(page, 5, false);
    const { work } = await measure(page, 3, true);
    const cells = [name, view, free.fps.toFixed(0), free.middle.toFixed(1), free.slowest.toFixed(1), `${(100 * free.drawn).toFixed(0)}%`, free.calls.toFixed(0), work.toFixed(1)];
    const widths = [9, 10, 10, 11, 15, 18, 12, 10];
    console.log(cells.map((c, i) => c.padEnd(widths[i])).join(" "));
  }
  await browser.close();
  await server.stop();
}
rmSync(temporary, { recursive: true });
