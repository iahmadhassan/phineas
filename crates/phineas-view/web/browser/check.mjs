// Checks the page in a real browser, against the files that it shows.
//
//   npm run browser -- <phineas program> <scan folder> <prompts file> [folder for screenshots]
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

const [program, folder, prompts, shots] = process.argv.slice(2);
if (!prompts) throw new Error("usage: npm run browser -- <phineas program> <scan folder> <prompts file> [screenshots]");
if (shots) mkdirSync(shots, { recursive: true });

const scan = readScan(folder);
const next = random(7);
const pick = (n) => Math.floor(next() * n);
const number = (text) => Number(text.replace("\u2212", "-"));
const settle = (page) => page.waitForTimeout(650); // The camera needs 450 ms.
const say = (text) => console.log(`ok   ${text}`);

/** All values of one prompt, and the same without their signs, smallest first. */
const load = (measure, prompt) => {
  const all = new Float32Array(scan.layers * scan.neurons);
  for (let i = 0; i < all.length; i++) {
    all[i] = scan.value(measure, prompt, Math.floor(i / scan.neurons), i % scan.neurons);
  }
  return all;
};
/** Worked out in another way than the page does: by counting one by one. */
const weakerThan = (values, value) => values.reduce((n, v) => n + (Math.abs(v) < Math.abs(value) ? 1 : 0), 0);
/** Check a sentence like "Stronger than 19% of all neurons" against the real rank. */
const checkStanding = (text, values, value, where) => {
  const weaker = weakerThan(values, value);
  const share = (100 * weaker) / values.length;
  const about = `${where}: "${text}", but ${weaker} of ${values.length} are weaker`;
  if (/^the strongest/i.test(text)) return assert.equal(weaker, values.length - 1, about);
  if (/^as weak as/i.test(text)) return assert.equal(weaker, 0, about);
  if (/^among the weakest 1%/i.test(text)) return assert.ok(weaker > 0 && share < 1, about);
  const said = Number(/^stronger than ([\d.]+)% of/i.exec(text)?.[1]);
  assert.ok(said < 100, about);
  // Close to the top it is rounded down, so that it never claims too much.
  if (share >= 99) assert.ok(said <= share && share - said < 0.1, about);
  else assert.ok(Math.abs(said - share) <= 0.5, about);
};
/** Where the colours of a scale end, by the definition: the smallest size that is not
    exceeded by at least this share of the values. */
const limitOf = (values, share) => {
  const sorted = [...values].map(Math.abs).sort((a, b) => a - b);
  return sorted[Math.ceil(share * sorted.length - 1e-6) - 1];
};

const server = await serve(program, folder, "--prompts", prompts);
const { browser, page, problems } = await open(server.url);
const screenshot = async (name) => {
  await settle(page);
  if (shots) await page.screenshot({ path: `${shots}/${name}.png` });
};
const choose = async (measure) => page.locator(`input[value=${measure}]`).check();
const showing = (measure, prompt) => page.waitForSelector(`#see[data-shown="0/${measure}/${prompt}"]`);
const search = async (text) => {
  await page.fill("#find", text);
  await page.press("#find", "Enter");
};
const reading = async () => number(await page.textContent("#exact"));
/** Where the selected neuron is in the 3D view. */
const selectedAt = async () => (await page.getAttribute("#stack", "data-selected")).split(",").map(Number);
await showing("mean_abs", 0);
await screenshot("whole-model");

// ---- Exact values ----
{
  const [L, N] = [scan.layers - 1, scan.neurons - 1];
  const corners = [[0, 0], [0, N], [L, 0], [L, N]];
  let [compared, ranks] = [0, 0];
  for (const prompt of scan.prompts.keys()) {
    await page.selectOption("#prompt", String(prompt));
    const places = [...corners, ...Array.from({ length: 6 }, () => [pick(L + 1), pick(N + 1)])];
    for (const measure of MEASURES) {
      if (scan.value(measure, prompt, 0, 0) === null) {
        assert.ok(await page.locator(`input[value=${measure}]`).isDisabled(), "an undefined mean cannot be chosen");
        continue;
      }
      await choose(measure);
      await showing(measure, prompt);
      const names = { mean_abs: ["Average strength", "mean absolute activation"], mean: ["Average with sign", "mean activation"], first: ["First token", "activation at the first token"], last: ["Last token", "activation at the last token"] };
      const legend = await page.textContent("#legend-title");
      assert.ok(legend.startsWith(names[measure].join(" ")), legend);
      const all = load(measure, prompt);
      for (const [layer, neuron] of places) {
        await search(`${layer}/${neuron}`);
        assert.equal(await page.textContent("#neuron h2"), `Layer ${layer}, neuron ${neuron}`);
        const expected = scan.value(measure, prompt, layer, neuron);
        assert.equal(Math.fround(await reading()), expected, `${measure} ${prompt} ${layer}/${neuron}`);
        const rounded = number((await page.textContent("#rounded")).replace(",", ""));
        assert.ok(Math.abs(rounded - expected) <= 0.0051 * Math.abs(expected), `${rounded} for ${expected}`);
        const where = `${measure} ${prompt} ${layer}/${neuron}`;
        checkStanding(await page.textContent("#standing"), all, expected, where);
        const own = all.subarray(layer * scan.neurons, (layer + 1) * scan.neurons);
        checkStanding(await page.textContent("#standing-layer"), own, expected, `${where} in its layer`);
        ranks += 2;
        const place = await page.textContent("#source");
        const row = measure.startsWith("mean") ? scan.prompts[prompt].mean_row : prompt;
        assert.ok(place.endsWith(`activations.safetensors ${measure}[${row}, ${layer}, ${neuron}]`), place);
        compared++;
      }
      // The other three numbers of the last neuron.
      const [layer, neuron] = places.at(-1);
      for (const other of MEASURES.filter((m) => m !== measure)) {
        const cell = page.locator(`[data-measure=${other}]`);
        const expected = scan.value(other, prompt, layer, neuron);
        await page.waitForFunction((m) => document.querySelector(`[data-measure=${m}]`).textContent !== "", other);
        if (expected === null) assert.equal(await cell.textContent(), "none, the prompt has one token");
        else assert.equal(Math.fround(number(await cell.getAttribute("data-exact"))), expected);
        compared++;
      }
    }
  }
  say(`${compared} values on the page equal the file, bit for bit, with the first and last neuron of the first and last layer in all ${scan.prompts.length} prompts`);
  say(`${ranks} sentences like "Stronger than 19%" agree with counting the weaker neurons one by one`);

  // The strongest, the weakest, and the example in the design.
  await page.selectOption("#prompt", "5");
  await choose("mean_abs");
  await showing("mean_abs", 5);
  const all = load("mean_abs", 5);
  await search("12/2400");
  assert.equal(scan.prompts[5].id, "maths-sums");
  assert.equal(await page.textContent("#standing"), "Stronger than 19% of all neurons for this prompt");
  const order = [...all.keys()].sort((a, b) => Math.abs(all[a]) - Math.abs(all[b]));
  for (const [i, words] of [[all.length - 1, /^The strongest of all neurons/], [all.length - 2, /^Stronger than 99\.99%/], [0, /^As weak as the weakest of all neurons/], [1, /^Among the weakest 1%/]]) {
    await search(`${Math.floor(order[i] / scan.neurons)}/${order[i] % scan.neurons}`);
    assert.match(await page.textContent("#standing"), words);
  }
  await page.keyboard.press("Escape");
  assert.equal(await page.textContent("#neuron h2"), "No neuron selected");
  assert.equal(await page.inputValue("#find"), "", "the search does not name a neuron that is not selected");
  await page.click("#strongest");
  const top = order.at(-1);
  assert.equal(await page.textContent("#neuron h2"), `Layer ${Math.floor(top / scan.neurons)}, neuron ${top % scan.neurons}`);

  // The exact value can be copied, and reads back as the same number.
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await choose("last");
  await showing("last", 5);
  await search("23/2539");
  await page.click("#copy");
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  assert.equal(Math.fround(Number(copied)), scan.value("last", 5, 23, 2539));
  await choose("mean_abs");
  say("the strongest, the weakest, 19% for 12/2400 in maths-sums, the button that selects the strongest, and Copy");
}

// ---- What the model read ----
{
  const texts = readFileSync(prompts, "utf8").trim().split("\n").map((line) => JSON.parse(line).text);
  for (const [i, text] of texts.entries()) {
    await page.selectOption("#prompt", String(i));
    assert.equal(await page.textContent("#prompt-text"), text);
    const hidden = await page.evaluate(() => {
      const box = document.getElementById("prompt-text");
      return box.scrollHeight > box.clientHeight + 1;
    });
    assert.equal(await page.locator("#prompt-all").isVisible(), hidden, `the button is there only when needed, ${i}`);
  }
  say(`the texts of all ${texts.length} prompts are on the page`);
}

// ---- Colours in both views, and one view selecting in the other ----
await page.selectOption("#prompt", "0");
await page.check("#only");
for (const [measure, compare] of [["mean_abs", "model"], ["first", "model"], ["mean_abs", "layer"], ["mean", "layer"]]) {
  await choose(measure);
  await page.locator(`input[name=compare][value=${compare}]`).check();
  await showing(measure, 0);
  await settle(page);
  const all = load(measure, 0);
  const shared = limitOf(all, 0.995);
  assert.equal(scaleFor(new Sizes(all), measure !== "mean_abs", 0.995).limit, shared);
  const view = await page.locator("#stack").boundingBox();
  const canvas = await page.locator("#heatmap").boundingBox();
  const map = { x: canvas.x + ROOM, y: canvas.y + ROOM, width: canvas.width - 2 * ROOM, height: canvas.height - 2 * ROOM };
  const [columns, rows] = [64, 76];
  const zoom = Math.min(view.width / (columns * 1.15), view.height / (rows * 1.15));
  let compared = 0;
  const ends = new Set();
  for (const layer of [0, 3, 11, 23]) {
    const limit = compare === "model" ? shared : limitOf(all.subarray(layer * scan.neurons, (layer + 1) * scan.neurons), 0.995);
    ends.add(limit);
    await page.fill("#layer-number", String(layer));
    await page.press("#layer-number", "Enter");
    await page.mouse.move(5, 5);
    await settle(page);
    const last = number((await page.locator("#ticks span").last().textContent()).replace(",", ""));
    assert.ok(Math.abs(last - limit) <= 0.0051 * limit, `the legend ends at ${last}, and the colours at ${limit}`);
    const drawn = await pixels(page, view);
    const flat = await pixels(page, map);
    for (let neuron = 0; neuron < scan.neurons; neuron++) {
      const [column, row] = [neuron % columns, Math.floor(neuron / columns)];
      // Beside the middle, where neurons beyond the range have a mark.
      const x = Math.floor(view.width / 2 + (column + 0.2 - columns / 2) * zoom);
      const y = Math.floor(view.height / 2 + (row + 0.2 - rows / 2) * zoom);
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
  assert.equal(compared, 4 * 2 * scan.neurons, "nothing on the page covers a neuron");
  assert.equal(ends.size, compare === "model" ? 1 : 4);
  const [title, subtitle, legend] = [await page.textContent("#title"), await page.textContent("#subtitle"), await page.textContent("#legend")];
  if (compare === "layer") {
    assert.match(title, /^Within each layer: |^Within layer 12: /);
    assert.match(subtitle, /Colours cannot be compared between layers/);
    assert.match(legend, /in layer 12 .*Each layer has its own numbers.*Do not compare colours between layers/s);
  } else {
    assert.match(subtitle, /All layers share one colour scale/);
    assert.match(legend, /One scale for the whole model/);
  }
  assert.match(legend, /Strong does not mean important/);
  say(`${compared} places of ${measure} have the legend's colour, in 3D and in the flat map together, with ${compare === "model" ? "one scale for the model" : "a scale for each layer"}`);
}
function selectedHere() {
  return -1; // Neuron 12/0 is selected, and layer 12 is not compared.
}
await page.uncheck("#only");
await page.locator("input[name=compare][value=model]").check();
await choose("mean_abs");
await showing("mean_abs", 0);

// ---- A marked neuron has its own colour, whatever is in front of it ----
{
  const all = load("mean_abs", 0);
  const shared = limitOf(all, 0.995);
  const ofLayers = Array.from({ length: scan.layers }, (_, l) => limitOf(all.subarray(l * scan.neurons, (l + 1) * scan.neurons), 0.995));
  let limits = Array(scan.layers).fill(shared);
  const chosen = JSON.parse(readFileSync(new URL("../../src/chosen_117.json", import.meta.url), "utf8")).neurons;
  const some = [...Array.from({ length: 40 }, () => [pick(scan.layers), pick(scan.neurons)]), ...chosen.slice(0, 40)];
  const own = ([layer, neuron]) => TABLE[tableIndex(all[layer * scan.neurons + neuron], limits[layer])];
  const near = (got, expected) => Math.max(...got.map((c, i) => Math.abs(c - expected[i]))) <= 1;
  const view = await page.locator("#stack").boundingBox();
  await page.click("#reset");
  await settle(page);
  let compared = 0;
  const checkMarked = async (places) => {
    for (const place of places) {
      await search(place.join("/"));
      await page.mouse.move(5, 5);
      await page.waitForTimeout(80);
      const [x, y] = await selectedAt();
      const got = (await pixels(page, { x: Math.floor(view.x + x) - 1, y: Math.floor(view.y + y), width: 3, height: 1 })).at(1, 0);
      compared++;
      assert.ok(near(got, own(place)), `marked ${place.join("/")}: drawn ${got}, legend ${own(place)}`);
    }
  };
  await checkMarked(some);
  // Each layer with its own scale.
  await page.locator("input[name=compare][value=layer]").check();
  limits = ofLayers;
  await checkMarked(some.slice(0, 40));
  await page.locator("input[name=compare][value=model]").check();
  limits = Array(scan.layers).fill(shared);
  // Sheets pushed together and pulled apart.
  const places = [];
  for (const spread of [0, 100]) {
    await page.locator("#spread").fill(String(spread));
    await settle(page);
    await checkMarked(some.slice(0, 15));
    places.push((await selectedAt()).join());
  }
  assert.notEqual(places[0], places[1], "the slider moves the sheets");
  // Zooming in from another layer ends at the right neuron.
  for (const place of some.slice(0, 12)) {
    await search(place.join("/"));
    await page.click(place[0] === scan.layers - 1 ? "#layer-down" : "#layer-up");
    await page.click("#zoom");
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
  assert.equal(compared, 80 + 40 + 30);
  say(`${compared} marked neurons have their own colour in the full stack, also with a scale for each layer and with the sheets moved, and zooming ended at the right one 12 times`);
}

// ---- The other controls ----
await page.check("#top-on");
await page.fill("#top", "117");
assert.match(await page.textContent("#keys"), /Faint: not in the top 117 of the whole model/);
await page.fill("#top", "");
assert.match(await page.textContent("#keys"), /top 117 of/, "an empty box changes nothing yet");
await page.fill("#top", "999999");
assert.doesNotMatch(await page.textContent("#keys"), /Faint/, "nothing is faint");
await page.press("#top", "Tab");
assert.equal(await page.inputValue("#top"), String(scan.layers * scan.neurons));
await page.fill("#top", "117");
await page.uncheck("#top-on");

assert.match(await page.textContent("#keys"), /Off the scale: 583 neurons, up to/);
await page.selectOption("#coverage", "0.999");
assert.match(await page.textContent("#keys"), /: 116 neurons/);
await page.check("#hold");
const held = await page.textContent("#ticks");
await page.selectOption("#prompt", "5");
await showing("mean_abs", 5);
assert.equal(await page.textContent("#ticks"), held, "the range is kept");
assert.equal(await page.textContent("#legend-scope"), `Scale kept from ${scan.prompts[0].id}`);
assert.ok(await page.locator("#coverage").isDisabled(), "it covers another share of this prompt");
await page.uncheck("#hold");
assert.ok(await page.locator("#coverage").isEnabled());
assert.notEqual(await page.textContent("#ticks"), held);
await page.selectOption("#coverage", "0.995");

// A prompt of one token has no mean. The page says so, and goes back afterwards.
{
  const single = scan.prompts.findIndex((p) => p.mean_row === null);
  assert.ok(single >= 0, "the scan needs a prompt with one token");
  await page.check("#hold");
  await page.selectOption("#prompt", String(single));
  await showing("first", single);
  assert.ok(await page.locator("input[value=mean_abs]").isDisabled());
  assert.match(await page.textContent("#measures"), /none, the prompt has one token/);
  assert.ok(await page.isChecked("input[value=first]"));
  assert.ok(!(await page.isChecked("#hold")), "the range of a mean does not hold for the first token");
  assert.match(await page.textContent("#keys"), /Above the scale.*Below the scale/s);
  await page.selectOption("#prompt", "5");
  await showing("mean_abs", 5);
  assert.ok(await page.isChecked("input[value=mean_abs]"));

  // If a prompt cannot be loaded, the words still belong to the values on the page.
  await page.reload(); // The page keeps arrays, so start without any.
  await showing("mean_abs", 0);
  await page.selectOption("#prompt", "5");
  await showing("mean_abs", 5);
  const loaded = () => page.waitForFunction(() => [...document.querySelectorAll("[data-measure]")].every((e) => e.textContent));
  await search("3/2247");
  await loaded();
  const before = await page.textContent("#neuron");
  await page.route("**/data/values/0/mean_abs/7", (route) => route.fulfill({ status: 500, body: "made to fail" }));
  await page.selectOption("#prompt", "7");
  await page.waitForFunction(() => !document.getElementById("problem").hidden);
  assert.match(await page.textContent("#problem"), /could not be loaded.*made to fail/s);
  assert.equal(await page.inputValue("#prompt"), "5");
  assert.equal(await page.textContent("#prompt-text"), JSON.parse(readFileSync(prompts, "utf8").split("\n")[5]).text);
  await search("3/2248");
  await search("3/2247");
  await loaded();
  assert.equal(await page.textContent("#neuron"), before, "still the values and the name of the old prompt");
  await page.unroute("**/data/values/0/mean_abs/7");
  await page.selectOption("#prompt", "7");
  await showing("mean_abs", 7);
  assert.ok(await page.locator("#problem").isHidden(), "the message goes away");
  assert.equal(Math.fround(await reading()), scan.value("mean_abs", 7, 3, 2247));
  problems.splice(0, problems.length, ...problems.filter((p) => !p.includes("status of 500")));
  await page.selectOption("#prompt", "5");
  await showing("mean_abs", 5);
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
  await search("12/2400");
  await settle(page);
  const before = await selectedAt();
  await page.mouse.move(view.x + before[0], view.y + before[1]);
  for (let i = 0; i < 12; i++) await page.mouse.wheel(0, -120);
  await settle(page);
  const after = await selectedAt();
  assert.ok(Math.hypot(after[0] - before[0], after[1] - before[1]) < 2.5, `moved from ${before} to ${after}`);
  await page.click("#reset");
  say("zooming goes towards the cursor");
}

// ---- No label covers a neuron, and pointing says what a thing is ----
{
  await page.keyboard.press("Escape");
  const turn = async (x, y) => (await page.mouse.move(...middle), await page.mouse.down(), await page.mouse.move(middle[0] + x, middle[1] + y, { steps: 5 }), await page.mouse.up());
  const views = [
    ["at the start", async () => {}],
    ["with sheets close together", async () => page.locator("#spread").fill("0")],
    ["with sheets far apart", async () => page.locator("#spread").fill("100")],
    ["turned right", async () => turn(180, 0)],
    ["turned left", async () => turn(-150, 60)],
    ["from above", async () => turn(0, 200)],
    ["as far up as it goes", async () => (await turn(0, 300), await turn(0, 300))],
    ["as far down as it goes", async () => (await turn(0, -300), await turn(0, -300))],
    ["as far right as it goes", async () => (await turn(400, 0), await turn(400, 0))],
    ["as far left as it goes", async () => (await turn(-400, 0), await turn(-400, 0), await turn(-400, 0))],
    ["from close up", async () => (await page.mouse.move(...middle), await page.mouse.wheel(0, -900))],
    ["with one sheet", async () => page.check("#only")],
  ];
  const counts = [];
  for (const [name, act] of views) {
    await page.click("#reset");
    await act();
    await page.mouse.move(5, 5);
    await settle(page);
    const boxes = await page.evaluate(() =>
      [...document.querySelectorAll("#labels span:not([hidden])")].map((e) => (({ x, y, width, height }) => ({ x, y, width, height, text: e.textContent }))(e.getBoundingClientRect())),
    );
    counts.push(boxes.length);
    await page.evaluate(() => (document.getElementById("labels").style.visibility = "hidden"));
    const drawn = await pixels(page, view);
    await page.evaluate(() => (document.getElementById("labels").style.visibility = ""));
    let violet = 0;
    for (let y = 0; y < view.height; y += 3) {
      for (let x = 0; x < view.width; x += 3) {
        const [red, green, blue] = drawn.at(x, y);
        if (blue - green > 9 && red > green) violet++;
      }
    }
    assert.ok(violet > 1500, `only ${violet} places show a neuron ${name}`);
    if (name.startsWith("as far")) {
      assert.ok(boxes.some((b) => b.text === "Text goes in") && boxes.some((b) => b.text === "Answer comes out"), `the direction is shown ${name}`);
      // No neuron touches the edge of the view, so the whole stack is on the screen.
      const isViolet = (x, y) => (([red, green, blue]) => blue - green > 9 && red > green)(drawn.at(x, y));
      const [right, bottom] = [Math.floor(view.width) - 2, Math.floor(view.height) - 2];
      for (let x = 1; x < right; x++) assert.ok(!isViolet(x, 1) && !isViolet(x, bottom), `the stack is cut off ${name}`);
      for (let y = 1; y < bottom; y++) assert.ok(!isViolet(1, y) && !isViolet(right, y), `the stack is cut off ${name}`);
    }
    for (const box of boxes) {
      for (let y = Math.ceil(box.y - view.y); y < box.y - view.y + box.height - 1; y++) {
        for (let x = Math.ceil(box.x - view.x); x < box.x - view.x + box.width - 1; x++) {
          const [red, green, blue] = drawn.at(x, y);
          // Only neurons are violet. The lines around sheets are grey or ink.
          assert.ok(blue - green <= 9 || red <= green, `"${box.text}" covers a neuron ${name}: ${[red, green, blue]}`);
        }
      }
    }
  }
  await page.uncheck("#only");
  assert.ok(counts[0] >= 14 && counts[2] >= 14, `only ${counts} labels`);
  const text = await page.textContent("#labels");
  assert.ok(text.includes("Text goes in") && text.includes("Answer comes out") && text.includes("Layer 0"));
  assert.equal(counts[0], scan.layers + 2, "every layer has its number at the start");

  await page.click("#reset");
  await settle(page);
  await search("12/2400");
  const [x, y] = await selectedAt();
  await page.keyboard.press("Escape");
  await page.check("#only");
  await settle(page);
  const sheet = { x: view.x + view.width / 2, y: view.y + view.height / 2 };
  await page.mouse.move(sheet.x, sheet.y);
  assert.match(await page.textContent("#tip"), /^Layer 12, neuron \d+.*(stronger than|weakest)/);
  const zoom = Math.min(view.width / (64 * 1.15), view.height / (76 * 1.15));
  await page.mouse.move(sheet.x - 33 * zoom, sheet.y); // Between the neurons and the edge.
  assert.equal(await page.textContent("#tip"), "Layer 124,864 neurons");
  await page.mouse.move(view.x + 8, view.y + 8);
  assert.ok(await page.locator("#tip").isHidden());
  await page.uncheck("#only");
  assert.ok(Number.isFinite(x + y));
  say(`no label covers a neuron in ${views.length} views, and pointing names a neuron or a sheet`);
}

// ---- The chosen 117 ----
await page.check("#chosen-on");
const words = await page.textContent("#evidence");
for (const part of ["Switching off these 117 neurons took two-digit sums from 95.7% to 0%.", "21.7%", "74.7", "97.9%", "Sums lost 100% of their accuracy", "the more harmful one took 2.1% of it on average", "held at its average value", "The colours still show the prompt maths-sums, not the experiment", "95% interval 96.7% to 99.3%", "Subtraction fell too, from 92.0% to 11.3%", "Another 117", "200 groups", "One model", "not what they do"]) {
  assert.ok(words.includes(part), part);
}
{
  const rows = await page.evaluate(() => [...document.querySelectorAll("#evidence tbody tr")].map((r) => [...r.children].map((c) => c.textContent)));
  const { tasks } = JSON.parse(readFileSync(new URL("../../src/chosen_117.json", import.meta.url), "utf8")).held_out;
  const keys = ["before", "chosen_off", "other_group_off", "random_mean", "random_lowest"];
  assert.deepEqual(rows.map((r) => r.slice(1)), keys.map((k) => tasks.map((t) => (100 * t[k]).toFixed(1))));
  assert.deepEqual(rows.map((r) => r[0]), ["None off", "These 117", "Another 117", "Random 117", "at worst"]);
}
assert.ok(!(await page.textContent("body")).toLowerCase().includes("addition neurons"));
{
  const { neurons } = JSON.parse(readFileSync(new URL("../../src/chosen_117.json", import.meta.url), "utf8"));
  const [layer, neuron] = neurons[0];
  await search(`${layer}/${neuron}`);
  assert.match(await page.textContent("#neuron-head"), / One of the 117$/);
  const next = Array.from({ length: scan.neurons }, (_, n) => n).find((n) => !neurons.some((p) => p[0] === layer && p[1] === n));
  await search(`${layer}/${next}`);
  assert.match(await page.textContent("#neuron-head"), /Not one of the 117$/);
  assert.ok(await page.locator("#elsewhere").isHidden());
  await page.click(layer === 0 ? "#layer-up" : "#layer-down");
  assert.ok(await page.locator("#elsewhere").isVisible(), "the neuron is on another layer than the flat view");
  for (let l = 0; l < scan.layers; l++) {
    await page.fill("#layer-number", String(l));
    await page.press("#layer-number", "Enter");
    const here = neurons.filter((p) => p[0] === l).length;
    assert.match(await page.textContent("#keys"), new RegExp(`The chosen 117: ${here || "none"} in layer ${l}$`));
  }
}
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
  assert.equal(Math.fround(number(await page.textContent("#exact"))), scan.value("mean_abs", 0, 23, 4863));
  if (shots) await page.screenshot({ path: `${shots}/no-webgl.png` });
  await browser.close();
  await again.stop();
  say("without WebGL there is a message, and the flat map still works");
}

// ---- The last neuron, at the corner of the flat map, has a whole mark ----
{
  const again = await serve(program, folder);
  const { browser, page, problems } = await open(again.url);
  await page.waitForSelector("#see[data-shown]");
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
    assert.equal(await page.textContent("#exact"), text);
    assert.equal(await page.textContent("#standing"), "Not a finite number, so it cannot be compared");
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
      const look = { signed: true, limits: new Float32Array(layers).fill(limit), faintBelow: 0, only: 2, selectedLayer: 2 };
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
  await page.waitForSelector("#see[data-shown]");
  assert.ok(await page.locator("#chosen-on").isDisabled(), "another model does not get the chosen 117");
  const view = await page.locator("#stack").boundingBox();
  await page.mouse.move(view.x + view.width / 2, view.y + view.height / 2);
  for (let i = 0; i < 30; i++) await page.mouse.wheel(0, 200); // As far out as it goes.
  const full = TABLE[TABLE_SIZE - 2];
  let found = 0;
  for (const measure of MEASURES) {
    await page.locator(`input[value=${measure}]`).check();
    for (let p = 0; p < prompts; p++) {
      await page.mouse.move(5, 5);
      await page.keyboard.press("Escape"); // A mark is as wide as many neurons here.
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

// ---- The guide of the first visit ----
{
  const first = await serve(program, folder);
  const { browser, page, problems } = await open(first.url, { guide: true, width: 1440, height: 900 });
  await page.waitForSelector("#guide:not([hidden])");
  const inside = async () => {
    const { x, y, width, height } = await page.locator("#guide").boundingBox();
    assert.ok(x >= 0 && y >= 0 && x + width <= 1440 && y + height <= 900);
  };
  const titles = [];
  for (let i = 0; i < 3; i++) {
    titles.push(await page.textContent("#guide-title"));
    await inside();
    await page.click("#guide-next");
  }
  assert.deepEqual(titles, ["A sheet is one layer", "A square is one neuron", "Darker is stronger"]);
  assert.ok(await page.locator("#guide").isHidden());
  const absent = async () => {
    await page.waitForSelector("#see[data-shown]");
    await page.waitForTimeout(300);
    assert.ok(await page.locator("#guide").isHidden(), "it does not come back by itself");
  };
  await page.reload();
  await absent();
  await first.stop();
  const second = await serve(program, folder); // Another port and another secret.
  problems.length = 0;
  await page.goto(second.url);
  await absent();
  await page.click("#help");
  assert.ok(await page.locator("#reference").isVisible());
  await page.click("#again");
  assert.ok(await page.locator("#reference").isHidden() && (await page.locator("#guide").isVisible()));
  await page.click("#guide-skip");
  assert.ok(await page.locator("#guide").isHidden());
  await page.click("#help");
  await page.click("#again");
  // Tab stays between its two buttons. Escape closes it and only it, also after a click on
  // the page, which the second step asks for.
  const focused = () => page.evaluate(() => document.activeElement.id);
  assert.equal(await focused(), "guide-next");
  await page.keyboard.press("Tab");
  assert.equal(await focused(), "guide-skip");
  await page.keyboard.press("Tab");
  assert.equal(await focused(), "guide-next");
  const map = await page.locator("#heatmap").boundingBox();
  await page.mouse.click(map.x + 60, map.y + 60);
  const selected = await page.textContent("#neuron h2");
  assert.match(selected, /^Layer 12, neuron/);
  await page.keyboard.press("Escape");
  assert.ok(await page.locator("#guide").isHidden());
  assert.equal(await page.textContent("#neuron h2"), selected);
  // Without the prompts file, the page says how to get the texts.
  assert.match(await page.textContent("#prompt-text"), /start phineas with --prompts/);
  await browser.close();
  await second.stop();
  // At 200% zoom the page is longer than the window. Each step brings its part to the screen.
  for (const [width, height] of [[720, 450], [1000, 700], [1280, 720]]) {
    const third = await serve(program, folder);
    const { browser, page } = await open(third.url, { guide: true, width, height, scale: width === 720 ? 2 : 1 });
    await page.waitForSelector("#guide:not([hidden])");
    for (const id of ["view", "heatmap", "legend"]) {
      await page.waitForTimeout(100);
      const [box, part] = [await page.locator("#guide").boundingBox(), await page.locator(`#${id}`).boundingBox()];
      assert.ok(box.y >= 0 && box.y + box.height <= height, `the note is on the screen at ${width} x ${height}`);
      const seen = Math.min(height, part.y + part.height) - Math.max(0, part.y);
      assert.ok(seen >= 0.95 * Math.min(part.height, height), `${id} is on the screen at ${width} x ${height}: ${seen} of ${part.height}`);
      await page.click("#guide-next");
    }
    if (width < 1100) {
      // What a click says is right under the picture, the wheel moves the page, and Tab
      // goes from top to bottom.
      const tops = await page.evaluate(() => ["see", "neuron", "layer", "choose"].map((id) => document.getElementById(id).getBoundingClientRect().top));
      assert.deepEqual(tops, [...tops].sort((a, b) => a - b));
      assert.ok(await page.evaluate(() => (document.getElementById("inspect").compareDocumentPosition(document.getElementById("choose")) & 4) > 0));
      await page.evaluate(() => scrollTo(0, 0));
      const stack = await page.locator("#stack").boundingBox();
      await page.mouse.move(stack.x + 100, Math.max(stack.y, 0) + 60);
      await page.mouse.wheel(0, 200);
      await page.waitForTimeout(300);
      assert.ok((await page.evaluate(() => scrollY)) > 100, "the wheel moves the page");
    }
    await browser.close();
    await third.stop();
  }
  say("the guide has 3 steps, can be skipped, stays away after a restart, and opens again from the help");
}

// ---- A text from a scan is only ever text ----
{
  const temporary = mkdtempSync(join(tmpdir(), "phineas-view-"));
  const texts = [
    `<img src=x onerror="document.title='broken'"><script>document.title='broken'</script>`,
    Array.from({ length: 60 }, (_, i) => `line ${i}`).join("\n"),
    "\u0627\u0631\u062f\u0648",
  ];
  writeScan(temporary, { layers: 2, neurons: 100, prompts: 3, value: (_, __, layer, neuron) => layer + neuron / 100, texts });
  const made = await serve(program, temporary, "--prompts", join(temporary, "prompts.jsonl"));
  const { browser, page, problems } = await open(made.url);
  await page.waitForSelector("#see[data-shown]");
  assert.equal(await page.textContent("#prompt-text"), texts[0]);
  assert.equal(await page.locator("#prompt-text *").count(), 0);
  assert.equal(await page.title(), "made-up/values in phineas");
  await page.selectOption("#prompt", "1");
  const height = async () => (await page.locator("#prompt-text").boundingBox()).height;
  const short = await height();
  await page.click("#prompt-all");
  assert.ok((await height()) > 2 * short, "Show all makes room for a long text");
  await page.click("#prompt-all");
  assert.equal(await height(), short);
  await page.selectOption("#prompt", "2");
  assert.equal(await page.evaluate(() => getComputedStyle(document.getElementById("prompt-text")).direction), "rtl");
  assert.deepEqual(problems, []);
  await browser.close();
  await made.stop();
  rmSync(temporary, { recursive: true });
  say("HTML in a prompt is shown as text, and a long text opens and closes");
}

// ---- Three sizes of window ----
for (const [width, height] of [[1280, 720], [1440, 900], [1920, 1080]]) {
  const again = await serve(program, folder, "--prompts", prompts);
  const { browser, page, problems } = await open(again.url, { width, height });
  await page.waitForSelector("#see[data-shown]");
  let texts = 0;
  for (const act of [
    async () => {},
    async () => (await page.check("#chosen-on"), await page.click("#strongest")),
    async () => (await page.uncheck("#chosen-on"), await page.check("input[value=mean]"), await page.check("input[value=layer]"), await page.check("#top-on")),
    async () => page.click("#help"),
  ]) {
    await act();
    await settle(page);
    const { wide, faint, tiny, count } = await page.evaluate(() => {
      const channel = (c) => (c / 255 <= 0.04045 ? c / 255 / 12.92 : ((c / 255 + 0.055) / 1.055) ** 2.4);
      const light = ([r, g, b]) => 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
      const parse = (text) => text.match(/[\d.]+/g).map(Number);
      const ground = (element) => {
        for (let e = element; e; e = e.parentElement) {
          const colour = parse(getComputedStyle(e).backgroundColor);
          if (colour[3] !== 0) return colour;
        }
        return [255, 255, 255];
      };
      const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
      const [faint, tiny] = [[], []];
      let count = 0;
      while (walker.nextNode()) {
        const element = walker.currentNode.parentElement;
        if (!walker.currentNode.data.trim() || !element.checkVisibility() || element.tagName === "NOSCRIPT") continue;
        const style = getComputedStyle(element);
        const [a, b] = [light(parse(style.color)), light(ground(element))].sort((x, y) => y - x);
        if ((a + 0.05) / (b + 0.05) < 4.5) faint.push(element.textContent);
        if (Number.parseFloat(style.fontSize) < 12) tiny.push(element.textContent);
        count++;
      }
      const wide = [...document.querySelectorAll("body, header, main, aside, section, #heading, #tools, #legend, table, dialog, dialog *")]
        .filter((e) => e.scrollWidth > e.clientWidth + 1 && e.clientWidth > 0)
        .map((e) => e.id || e.tagName);
      return { wide, faint, tiny, count };
    });
    assert.deepEqual({ wide, faint, tiny }, { wide: [], faint: [], tiny: [] }, `${width} x ${height}`);
    texts += count;
  }
  await page.keyboard.press("Escape");
  for (const id of ["title", "legend", "reset", "caution", "neuron-head", "prompt-text"]) {
    const box = await page.locator(`#${id}`).boundingBox();
    assert.ok(box.y >= 0 && box.y + box.height <= height && box.x + box.width <= width, `${id} is on the screen at ${width} x ${height}`);
  }
  // The value, its uncertainty and its source are read together, also with the experiment on.
  await page.uncheck("#top-on");
  for (const experiment of [false, true]) {
    await page.locator("#chosen-on").setChecked(experiment);
    for (const measure of ["mean_abs", "mean"]) {
      await page.check(`input[value=${measure}]`);
      await settle(page);
      for (const id of ["exact", "standing-layer", "origin"]) {
        const box = await page.locator(`#${id}`).boundingBox();
        assert.ok(box.y + box.height <= height, `${id} is on the screen at ${width} x ${height}: ${box.y + box.height}`);
      }
    }
  }
  assert.ok((await page.locator("header").boundingBox()).height < 50, "the top bar is one line");
  assert.deepEqual(problems, []);
  await browser.close();
  await again.stop();
  say(`${width} x ${height}: nothing is cut off, and ${texts} pieces of text have a contrast of 4.5 or more`);
}
