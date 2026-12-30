// Checks the page in a real browser, against the files that it shows.
//
//   npm run browser -- <phineas program> <scan folder> [folder for screenshots]
//
// The scan must be of Qwen/Qwen2.5-0.5B, with a prompt of one token among its prompts.
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { buildSync } from "esbuild";

import { ROOM } from "../src/heatmap.ts";
import { GLASS, Sizes, TABLE, TABLE_SIZE, scaleFor, tableIndex } from "../src/scale.ts";
import { MEASURES, open, pixels, random, readScan, serve, writeScan } from "./common.mjs";

const [program, folder, shots] = process.argv.slice(2);
if (!folder) throw new Error("usage: npm run browser -- <phineas program> <scan folder> [screenshots]");
if (shots) mkdirSync(shots, { recursive: true });

const scan = readScan(folder);
const next = random(7);
const pick = (n) => Math.floor(next() * n);
const number = (text) => Number(text.replace("\u2212", "-"));
const settle = (page) => page.waitForTimeout(650); // The camera needs 450 ms.
const say = (text) => console.log(`ok   ${text}`);

const server = await serve(program, folder);
const { browser, page, problems } = await open(server.url);
const screenshot = async (name) => {
  await settle(page);
  if (shots) await page.screenshot({ path: `${shots}/${name}.png` });
};
const choose = async (measure) => page.locator(`input[value=${measure}]`).check({ force: true });
const search = async (text) => {
  await page.fill("#find", text);
  await page.press("#find", "Enter");
};
const reading = async () => number(await page.textContent("#reading"));
await page.waitForSelector("#legend-title:not(:empty)");
await screenshot("whole-model");

// ---- Exact values ----
{
  const [L, N] = [scan.layers - 1, scan.neurons - 1];
  const corners = [[0, 0], [0, N], [L, 0], [L, N]];
  let compared = 0;
  for (const prompt of scan.prompts.keys()) {
    await page.selectOption("#prompt", String(prompt));
    const places = [...corners, ...Array.from({ length: 6 }, () => [pick(L + 1), pick(N + 1)])];
    for (const measure of MEASURES) {
      if (scan.value(measure, prompt, 0, 0) === null) {
        assert.ok(await page.locator(`input[value=${measure}]`).isDisabled(), "an undefined mean cannot be chosen");
        continue;
      }
      await choose(measure);
      await page.waitForFunction(
        ([id, words]) => {
          const title = document.getElementById("legend-title").textContent;
          return title.includes(`prompt ${id}`) && title.startsWith(words);
        },
        [scan.prompts[prompt].id, { mean_abs: "Mean abs", mean: "Mean act", first: "Activation at the f", last: "Activation at the l" }[measure]],
      );
      for (const [layer, neuron] of places) {
        await search(`${layer}/${neuron}`);
        assert.equal(await page.textContent("#neuron h2"), `Layer ${layer}, neuron ${neuron}`);
        const expected = scan.value(measure, prompt, layer, neuron);
        assert.equal(Math.fround(await reading()), expected, `${measure} ${prompt} ${layer}/${neuron}`);
        const place = await page.textContent("#source");
        const row = measure.startsWith("mean") ? scan.prompts[prompt].mean_row : prompt;
        assert.ok(place.endsWith(`activations.safetensors${measure}[${row}, ${layer}, ${neuron}]`), place);
        compared++;
      }
      // The other three numbers of the last neuron.
      const [layer, neuron] = places.at(-1);
      for (const other of MEASURES.filter((m) => m !== measure)) {
        const cell = page.locator(`[data-measure=${other}]`);
        const expected = scan.value(other, prompt, layer, neuron);
        await page.waitForFunction((m) => document.querySelector(`[data-measure=${m}]`).textContent !== "", other);
        const text = await cell.textContent();
        if (expected === null) assert.equal(text, "Undefined for one token");
        else assert.equal(Math.fround(number(text)), expected);
        compared++;
      }
    }
  }
  say(`${compared} values on the page equal the file, bit for bit, with the first and last neuron of the first and last layer in all ${scan.prompts.length} prompts`);
}

// ---- Colours in both views, and one view selecting in the other ----
await page.selectOption("#prompt", "0");
await page.check("#only");
for (const measure of ["mean_abs", "first"]) {
  await choose(measure);
  await settle(page);
  const all = new Float32Array(scan.layers * scan.neurons);
  for (let i = 0; i < all.length; i++) {
    all[i] = scan.value(measure, 0, Math.floor(i / scan.neurons), i % scan.neurons);
  }
  const { limit } = scaleFor(new Sizes(all), measure !== "mean_abs", 0.995);
  const view = await page.locator("#stack").boundingBox();
  const canvas = await page.locator("#heatmap").boundingBox();
  const map = { x: canvas.x + ROOM, y: canvas.y + ROOM, width: canvas.width - 2 * ROOM, height: canvas.height - 2 * ROOM };
  const label = await page.locator("#title").boundingBox();
  const [columns, rows] = [64, 76];
  const zoom = Math.min(view.width / (columns * 1.15), view.height / (rows * 1.15));
  let [compared, covered] = [0, 0];
  for (const layer of [0, 3, 11, 23]) {
    await page.fill("#layer-number", String(layer));
    await page.press("#layer-number", "Enter");
    await page.mouse.move(5, 5);
    await settle(page);
    const drawn = await pixels(page, view);
    const flat = await pixels(page, map);
    for (let neuron = 0; neuron < scan.neurons; neuron++) {
      const [column, row] = [neuron % columns, Math.floor(neuron / columns)];
      // Beside the middle, where neurons beyond the range have a mark.
      const x = Math.floor(view.width / 2 + (column + 0.2 - columns / 2) * zoom);
      const y = Math.floor(view.height / 2 + (row + 0.2 - rows / 2) * zoom);
      if (x < label.x - view.x + label.width + 1 && y < label.y - view.y + label.height + 1) {
        covered++; // By the model's name.
        continue;
      }
      const expected = TABLE[tableIndex(all[layer * scan.neurons + neuron], limit)];
      const cell = map.width / columns;
      for (const [name, got] of [
        ["3D", drawn.at(x, y)],
        ["flat", flat.at(Math.floor((column + 0.1) * cell), Math.floor((row + 0.1) * cell))],
      ]) {
        const off = Math.max(...got.map((c, i) => Math.abs(c - expected[i])));
        if (neuron !== selectedHere(layer) && off > 1) {
          assert.fail(`${name} ${measure} ${layer}/${neuron}: drawn ${got}, legend ${expected}`);
        }
        compared++;
      }
    }
    const [column, row] = [pick(columns), 20 + pick(rows - 20)];
    await page.mouse.click(view.x + view.width / 2 + (column + 0.5 - columns / 2) * zoom, view.y + view.height / 2 + (row + 0.5 - rows / 2) * zoom);
    assert.equal(await page.textContent("#neuron h2"), `Layer ${layer}, neuron ${row * columns + column}`);
    await page.mouse.click(map.x + ((column + 0.5) * map.width) / columns, map.y + ((rows - row - 0.5) * map.height) / rows);
    assert.equal(await page.textContent("#neuron h2"), `Layer ${layer}, neuron ${(rows - row - 1) * columns + column}`);
    await search("12/0");
    await page.fill("#layer-number", String(layer));
  }
  assert.ok(covered < 4 * 120, `the model's name covers ${covered} neurons of 4 sheets`);
  say(`${compared} places of ${measure} have the legend's colour, in 3D and in the flat map together (${covered} neurons not compared, under the model's name)`);
}
function selectedHere() {
  return -1; // Neuron 12/0 is selected, and layer 12 is not compared.
}
await page.uncheck("#only");
await choose("mean_abs");

// ---- A marked neuron has its own colour, whatever is in front of it ----
{
  const all = new Float32Array(scan.layers * scan.neurons);
  for (let i = 0; i < all.length; i++) all[i] = scan.value("mean_abs", 0, Math.floor(i / scan.neurons), i % scan.neurons);
  const { limit } = scaleFor(new Sizes(all), false, 0.995);
  const chosen = JSON.parse(readFileSync(new URL("../../src/chosen_117.json", import.meta.url), "utf8")).neurons;
  const some = [...Array.from({ length: 40 }, () => [pick(scan.layers), pick(scan.neurons)]), ...chosen.slice(0, 40)];
  const own = ([layer, neuron]) => TABLE[tableIndex(all[layer * scan.neurons + neuron], limit)];
  const near = (got, expected) => Math.max(...got.map((c, i) => Math.abs(c - expected[i]))) <= 1;
  const view = await page.locator("#stack").boundingBox();
  await page.click("#reset");
  await settle(page);
  let compared = 0;
  for (const place of some) {
    await search(place.join("/"));
    await page.mouse.move(5, 5);
    await page.waitForTimeout(80);
    const name = await page.locator("#layer-names .pin").boundingBox();
    const centre = name.x > view.x + view.width - 60 - name.width ? null : name.x - 16;
    if (centre === null) continue; // The name is on the other side.
    const got = (await pixels(page, { x: Math.floor(centre) - 1, y: Math.floor(name.y + 7), width: 3, height: 1 })).at(1, 0);
    compared++;
    assert.ok(near(got, own(place)), `marked ${place.join("/")}: drawn ${got}, legend ${own(place)}`);
  }
  // Zooming in from another layer ends at the right neuron.
  for (const place of some.slice(0, 12)) {
    await search(place.join("/"));
    await page.click(place[0] === scan.layers - 1 ? "#layer-down" : "#layer-up");
    await page.click("text=Zoom to it in 3D");
    await page.mouse.move(5, 5);
    await settle(page);
    assert.equal(await page.inputValue("#layer-number"), String(place[0]));
    const drawn = await pixels(page, view);
    // Beside the middle, where a value beyond the range has a light mark.
    const got = drawn.at(Math.round(view.width / 2) - 8, Math.round(view.height / 2) - 8);
    assert.ok(near(got, own(place)), `zoomed to ${place.join("/")}: drawn ${got}, legend ${own(place)}`);
    await page.uncheck("#only");
  }
  await page.click("#reset");
  await page.keyboard.press("Escape");
  await settle(page);
  assert.ok(compared > 60, `only ${compared} marked neurons were compared`);
  say(`${compared} marked neurons have their own colour in the full stack, and zooming ended at the right one 12 times`);
}

// ---- The other controls ----
await page.check("#top-on");
await page.fill("#top", "117");
assert.match(await page.textContent("#keys"), /Faint: not in the top 117/);
await page.uncheck("#top-on");

assert.match(await page.textContent("#keys"), /Above 0\.\d+: 583 neurons/);
await page.selectOption("#coverage", "0.999");
assert.match(await page.textContent("#keys"), /: 116 neurons/);
await page.check("#hold");
const held = await page.textContent("#ticks");
await page.selectOption("#prompt", "5");
await page.waitForFunction(() => document.getElementById("legend-title").textContent.includes("maths-sums"));
assert.equal(await page.textContent("#ticks"), held, "the range is kept");
await page.uncheck("#hold");
assert.notEqual(await page.textContent("#ticks"), held);
await page.selectOption("#coverage", "0.995");

// A prompt of one token has no mean. The page says so, and goes back afterwards.
{
  const single = scan.prompts.findIndex((p) => p.mean_row === null);
  assert.ok(single >= 0, "the scan needs a prompt with one token");
  const title = (part) => page.waitForFunction((p) => document.getElementById("legend-title").textContent.includes(p), part);
  await page.check("#hold");
  await page.selectOption("#prompt", String(single));
  await title("so it has no mean");
  assert.ok(await page.isChecked("input[value=first]"));
  assert.ok(!(await page.isChecked("#hold")), "the range of a mean does not hold for the first token");
  assert.match(await page.textContent("#keys"), /Above .*Below /s);
  await page.selectOption("#prompt", "5");
  await title("Mean absolute activation");
  assert.ok(await page.isChecked("input[value=mean_abs]"));

  // If a prompt cannot be loaded, the words still belong to the values on the page.
  await page.reload(); // The page keeps arrays, so start without any.
  await title("Mean absolute activation");
  await page.selectOption("#prompt", "5");
  await title("maths-sums");
  const loaded = () => page.waitForFunction(() => [...document.querySelectorAll("[data-measure]")].every((e) => e.textContent));
  await search("3/2247");
  await loaded();
  const before = await page.textContent("#neuron");
  await page.route("**/data/values/0/mean_abs/7", (route) => route.fulfill({ status: 500, body: "made to fail" }));
  await page.selectOption("#prompt", "7");
  await page.waitForFunction(() => !document.getElementById("problem").hidden);
  assert.match(await page.textContent("#problem"), /could not be loaded.*made to fail/s);
  assert.equal(await page.inputValue("#prompt"), "5");
  await search("3/2248");
  await search("3/2247");
  await loaded();
  assert.equal(await page.textContent("#neuron"), before, "still the values and the name of the old prompt");
  await page.unroute("**/data/values/0/mean_abs/7");
  await page.selectOption("#prompt", "7");
  await title(`prompt ${scan.prompts[7].id}`);
  assert.ok(await page.locator("#problem").isHidden(), "the message goes away");
  assert.equal(Math.fround(await reading()), scan.value("mean_abs", 7, 3, 2247));
  problems.splice(0, problems.length, ...problems.filter((p) => !p.includes("status of 500")));
  await page.selectOption("#prompt", "5");
  await title("maths-sums");
  say("a prompt without a mean, and a prompt that cannot be loaded");
}

for (const [text, words] of [["24/0", "Layers go from 0 to 23"], ["0/4864", "Neurons go from 0 to 4863"], ["x", "for example 3/2247"]]) {
  await search(text);
  assert.ok((await page.textContent("#find-problem")).includes(words));
}
await search("3/2247");
assert.ok(await page.locator("#find-problem").isHidden());
assert.equal(await page.inputValue("#layer-number"), "3");
await screenshot("selected-neuron");

await page.focus("#heatmap");
await page.keyboard.press("ArrowRight");
await page.keyboard.press("ArrowDown");
await page.keyboard.press("PageDown");
assert.equal(await page.textContent("#neuron h2"), `Layer 4, neuron ${2247 + 1 + 64}`);

const view = await page.locator("#stack").boundingBox();
const middle = [view.x + view.width / 2, view.y + view.height / 2];
const picture = async () => (await page.screenshot({ clip: view })).toString("base64");
const home = await (async () => (await page.click("#reset"), await page.mouse.move(5, 5), await settle(page), picture()))();
for (const [name, act] of [
  ["turn", async () => (await page.mouse.move(...middle), await page.mouse.down(), await page.mouse.move(middle[0] + 90, middle[1] + 40, { steps: 5 }), await page.mouse.up())],
  ["move", async () => (await page.mouse.move(...middle), await page.mouse.down({ button: "right" }), await page.mouse.move(middle[0] + 90, middle[1] + 40, { steps: 5 }), await page.mouse.up({ button: "right" }))],
  ["zoom", async () => (await page.mouse.move(...middle), await page.mouse.wheel(0, -600))],
]) {
  const before = await page.textContent("#neuron h2");
  await act();
  await page.mouse.move(5, 5);
  await settle(page);
  assert.notEqual(await picture(), home, `${name} changes the picture`);
  assert.equal(await page.textContent("#neuron h2"), before, `${name} does not select`);
  await page.click("#reset");
  await page.mouse.move(5, 5);
  await settle(page);
  assert.equal(await picture(), home, `reset undoes ${name}`);
}
say("prompt, value, range, top N, search, keyboard, turn, move, zoom and reset");

// The point under the cursor stays where it is while zooming.
{
  const target = page.locator("#layer-names .pin");
  await search("12/2400");
  await settle(page);
  const box = await target.boundingBox();
  const at = [box.x - 16, box.y + box.height / 2];
  await page.mouse.move(...at);
  for (let i = 0; i < 12; i++) await page.mouse.wheel(0, -120);
  await settle(page);
  const after = await target.boundingBox();
  assert.ok(Math.hypot(after.x - box.x, after.y - box.y) < 2.5, `moved ${after.x - box.x}, ${after.y - box.y}`);
  await page.click("#reset");
  say("zooming goes towards the cursor");
}

// ---- The chosen 117 ----
await page.check("#chosen-on");
const words = await page.textContent("#evidence");
for (const part of ["95.7%", "0.0%", "21.7%", "74.7%", "97.9%", "96.7% to 99.3%", "Subtraction fell from 92.0% to 11.3%", "Another 117 off", "one model"]) {
  assert.ok(words.includes(part), part);
}
assert.ok(!(await page.textContent("body")).toLowerCase().includes("addition neurons"));
await screenshot("chosen-117");
await page.uncheck("#chosen-on");
assert.ok(await page.locator("#evidence").isHidden());
say("the chosen 117 come with their result and its limits");

await search("23/2539");
await page.check("#only");
await screenshot("one-layer");

// ---- When things go wrong ----
await page.evaluate(() => {
  const gl = document.getElementById("stack").getContext("webgl2");
  window.lost = gl.getExtension("WEBGL_lose_context");
  window.lost.loseContext();
});
await page.waitForTimeout(200);
await page.evaluate(() => window.lost.restoreContext());
await page.mouse.move(5, 5);
await settle(page);
const back = await pixels(page, view);
let coloured = 0;
for (let x = 300; x < 800; x += 7) if (back.at(x, 400).join() !== GLASS.join()) coloured++;
assert.ok(coloured > 40, "the picture comes back after the graphics card was reset");

assert.deepEqual(problems.filter((p) => !p.includes("Context Lost") && !p.includes("Context Restored")), []);
await server.stop();
await page.selectOption("#prompt", "2");
await page.waitForFunction(() => document.getElementById("problem").textContent.includes("no longer answering"));
await browser.close();
say("a lost graphics context, and a stopped server");

{
  const again = await serve(program, folder);
  const { browser, page } = await open(again.url, { args: ["--disable-3d-apis"] });
  await page.waitForFunction(() => document.getElementById("problem").textContent.includes("needs WebGL 2"));
  await page.fill("#find", "23/4863");
  await page.press("#find", "Enter");
  assert.equal(Math.fround(number(await page.textContent("#reading"))), scan.value("mean_abs", 0, 23, 4863));
  if (shots) await page.screenshot({ path: `${shots}/no-webgl.png` });
  await browser.close();
  await again.stop();
  say("without WebGL there is a message, and the flat map still works");
}

// ---- The last neuron, at the corner of the flat map, has a whole mark ----
{
  const again = await serve(program, folder);
  const { browser, page, problems } = await open(again.url);
  await page.waitForSelector("#legend-title:not(:empty)");
  for (const [place, x, y] of [["23/4863", 1, 1], ["0/0", 0, 0]]) {
    await page.fill("#find", place);
    await page.press("#find", "Enter");
    await page.waitForTimeout(100);
    const box = await page.locator("#heatmap").boundingBox();
    const cell = (box.width - 2 * ROOM) / 64;
    const centre = [ROOM + cell / 2 + x * 63 * cell, ROOM + cell / 2 + y * 75 * cell];
    const drawn = await pixels(page, box);
    for (const [dx, dy] of [[1, 1], [1, -1], [-1, 1], [-1, -1]]) {
      // The dark corner is 8 or 9 pixels away in each direction.
      const dark = [7, 8, 9].some((d) => drawn.at(Math.floor(centre[0] + dx * d), Math.floor(centre[1] + dy * d)).every((c) => c < 90));
      assert.ok(dark, `corner ${dx}, ${dy} of the mark on ${place}`);
    }
  }
  assert.deepEqual(problems, []);
  await browser.close();
  await again.stop();
  say("the marks on the first and the last neuron are whole");
}

// ---- Values that are not numbers ----
{
  const temporary = mkdtempSync(join(tmpdir(), "phineas-view-"));
  const special = [Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY];
  writeScan(temporary, { layers: 2, neurons: 100, prompts: 1, value: (_, __, layer, neuron) => (layer === 0 && neuron < 3 ? special[neuron] : neuron / 100) });
  const made = await serve(program, temporary);
  const { browser, page, problems } = await open(made.url);
  await page.waitForFunction(() => document.getElementById("keys").textContent.includes("3 values are not finite numbers"));
  for (const [i, text] of ["NaN", "Infinity", "-Infinity"].entries()) {
    await page.fill("#find", `0/${i}`);
    await page.press("#find", "Enter");
    assert.equal(await page.textContent("#reading"), text);
    assert.ok((await page.textContent("#neuron")).includes("None: not a finite number"));
    await page.waitForTimeout(100);
  }
  assert.deepEqual(problems, []);
  await browser.close();
  await made.stop();
  rmSync(temporary, { recursive: true });
  say("values that are not finite are named, and do not stop the page");
}

// ---- Several frames of the same neurons, for a later version. The page shows one today. ----
{
  const { outputFiles } = buildSync({
    stdin: {
      contents: 'export { Stack } from "./stack.ts"; export { gridFor } from "./grid.ts"; export { TABLE, tableIndex } from "./scale.ts";',
      resolveDir: fileURLToPath(new URL("../src", import.meta.url)),
    },
    bundle: true,
    write: false,
    format: "iife",
    globalName: "drawing",
  });
  const again = await serve(program, folder);
  const { browser, page, problems } = await open(again.url);
  await page.goto("about:blank"); // The page itself refuses code from elsewhere.
  const result = await page.evaluate(`${outputFiles[0].text}
    (async () => {
      // Not this model's size, and the last row of a sheet is not full.
      const [layers, neurons, limit] = [5, 1003, 1];
      const grid = drawing.gridFor(neurons);
      const canvas = document.createElement("canvas");
      canvas.style.cssText = "position: fixed; inset: 0; width: 900px; height: 900px";
      document.body.append(canvas);
      const look = { scale: { signed: true, limit }, faintBelow: 0, only: 2, selectedLayer: 2 };
      const stack = new drawing.Stack(canvas, grid, layers, look);
      stack.resize(900, 900, 1);
      const frame = (seed) => Float32Array.from({ length: layers * neurons }, (_, i) => Math.sin(i * 12.9898 + seed) * 0.99);
      const [a, b] = [frame(1), frame(2)];
      const places = () => JSON.stringify(Array.from({ length: layers * neurons }, (_, i) => stack.projectNeuron({ layer: Math.floor(i / neurons), neuron: i % neurons })));
      const picture = async (key, values) => {
        stack.show(key, values);
        await new Promise((done) => (stack.onDraw = done));
        const copy = new OffscreenCanvas(900, 900).getContext("2d");
        copy.drawImage(canvas, 0, 0);
        const { data } = copy.getImageData(0, 0, 900, 900);
        let wrong = 0;
        for (let neuron = 0; neuron < neurons; neuron++) {
          const { x, y } = stack.projectNeuron({ layer: 2, neuron });
          const at = 4 * (Math.floor(y) * 900 + Math.floor(x));
          const expected = drawing.TABLE[drawing.tableIndex(values[2 * neurons + neuron], limit)];
          if (expected.some((c, i) => Math.abs(c - data[at + i]) > 1)) wrong++;
        }
        return { wrong, places: places(), data: data.join() };
      };
      stack.faceLayer(2, false);
      const [first, second, back] = [await picture("a", a), await picture("b", b), await picture("a", a)];
      return {
        wrong: [first.wrong, second.wrong, back.wrong],
        moved: first.places !== second.places,
        changed: first.data !== second.data,
        same: first.data === back.data,
      };
    })()`);
  assert.deepEqual(result, { wrong: [0, 0, 0], moved: false, changed: true, same: true });
  assert.deepEqual(problems, []);
  await browser.close();
  await again.stop();
  say("two frames of 5 x 1,003 neurons: each has its own colours, no neuron moves, and going back gives the same picture");
}

// ---- Zoomed out, the strongest neuron stays visible ----
{
  const temporary = mkdtempSync(join(tmpdir(), "phineas-view-"));
  const [layers, neurons, prompts] = [24, 4864, 10];
  // The corners of the first and last sheet, which are the closest to an edge, and others.
  const corners = [0, 63, 75 * 64, 4863].flatMap((n) => [[0, n], [layers - 1, n]]);
  const lone = new Map();
  for (const measure of MEASURES) {
    for (let p = 0; p < prompts; p++) lone.set(`${measure}${p}`, corners.pop() ?? [pick(layers), pick(neurons)]);
  }
  writeScan(temporary, {
    layers,
    neurons,
    prompts,
    value: (measure, prompt, layer, neuron) => {
      const [l, n] = lone.get(`${measure}${prompt}`);
      return l === layer && n === neuron ? 1 : 0;
    },
  });
  const made = await serve(program, temporary);
  const { browser, page, problems } = await open(made.url);
  await page.waitForSelector("#legend-title:not(:empty)");
  assert.ok(await page.locator("#chosen-on").isDisabled(), "another model does not get the chosen 117");
  const view = await page.locator("#stack").boundingBox();
  await page.mouse.move(view.x + view.width / 2, view.y + view.height / 2);
  for (let i = 0; i < 30; i++) await page.mouse.wheel(0, 200); // As far out as it goes.
  const full = TABLE[TABLE_SIZE - 2];
  let found = 0;
  for (const measure of MEASURES) {
    await page.locator(`input[value=${measure}]`).check({ force: true });
    for (let p = 0; p < prompts; p++) {
      await page.mouse.move(5, 5);
      await page.keyboard.press("Escape"); // The name of a selected neuron covers others.
      assert.equal(await page.textContent("#neuron h2"), "No neuron selected");
      await page.selectOption("#prompt", String(p));
      await page.waitForTimeout(150);
      const [layer, neuron] = lone.get(`${measure}${p}`);
      const drawn = await pixels(page, view);
      const hits = drawn.find(full);
      assert.ok(hits.length > 0, `${measure} ${p}: ${layer}/${neuron} is not visible`);
      const [x, y] = hits[0];
      await page.mouse.click(view.x + x + 0.5, view.y + y + 0.5);
      assert.equal(await page.textContent("#neuron h2"), `Layer ${layer}, neuron ${neuron}`);
      found++;
    }
  }
  assert.deepEqual(problems, []);
  await browser.close();
  await made.stop();
  rmSync(temporary, { recursive: true });
  say(`${found} of ${found} lone neurons stay visible and clickable at the smallest zoom`);
}
