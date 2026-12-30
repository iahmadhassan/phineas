// Shared by the checks that need a browser. They use the Chrome that is installed.
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";

import { chromium } from "playwright-core";

export const MEASURES = ["mean_abs", "mean", "first", "last"];

/** Start `phineas view`, and give back the address that it prints. */
export async function serve(program, folder) {
  const server = spawn(program, ["view", folder, "--no-open"], { stdio: ["ignore", "pipe", "inherit"] });
  process.on("exit", () => server.kill()); // Also when a check fails.
  const url = await new Promise((resolve, reject) => {
    let text = "";
    server.stdout.on("data", (chunk) => {
      text += chunk;
      const match = /http:\/\/127\.0\.0\.1:\d+\//.exec(text);
      if (match) resolve(match[0]);
    });
    server.on("exit", (code) => reject(new Error(`phineas stopped with code ${code}`)));
  });
  return { url, stop: () => new Promise((done) => server.on("exit", done) && server.kill()) };
}

/** A browser page. Any error in it, and any request to another computer, is collected. */
export async function open(url, { args = [], headless = true, width = 1600, height = 950, scale = 1 } = {}) {
  const browser = await chromium.launch({
    channel: "chrome",
    headless,
    args: ["--enable-gpu", "--ignore-gpu-blocklist", ...args],
  });
  const page = await browser.newPage({ viewport: { width, height }, deviceScaleFactor: scale });
  const problems = [];
  page.on("console", (m) => ["error", "warning"].includes(m.type()) && problems.push(m.text()));
  page.on("pageerror", (e) => problems.push(e.message));
  page.on("request", (r) => {
    if (!r.url().startsWith(url) && !r.url().startsWith("data:")) problems.push(`request to ${r.url()}`);
  });
  await page.goto(url);
  return { browser, page, problems };
}

/** A reader of its own for the arrays of a scan, to compare the page with. */
export function readScan(folder) {
  const scan = JSON.parse(readFileSync(`${folder}/scan.json`, "utf8"));
  const file = readFileSync(`${folder}/activations.safetensors`);
  const size = Number(file.readBigUInt64LE(0));
  const header = JSON.parse(file.subarray(8, 8 + size).toString("utf8"));
  const { layers, neurons_per_layer: neurons } = scan.model;
  return {
    layers,
    neurons,
    prompts: scan.prompts,
    /** The value in the file, or null if it is undefined. */
    value(measure, prompt, layer, neuron) {
      const row = measure.startsWith("mean") ? scan.prompts[prompt].mean_row : prompt;
      if (row === null) return null;
      const { data_offsets, shape } = header[measure];
      const at = (row * shape[1] + layer) * shape[2] + neuron;
      return file.readFloatLE(8 + size + data_offsets[0] + 4 * at);
    },
  };
}

/** Write a scan with made-up values, in the format of `phineas scan`. */
export function writeScan(folder, { layers, neurons, prompts, value }) {
  mkdirSync(folder, { recursive: true });
  const each = prompts * layers * neurons;
  const arrays = MEASURES.map((measure) => {
    const array = new Float32Array(each);
    for (let i = 0; i < each; i++) {
      const at = Math.floor(i / neurons);
      array[i] = value(measure, Math.floor(at / layers), at % layers, i % neurons);
    }
    return Buffer.from(array.buffer);
  });
  const shape = [prompts, layers, neurons];
  const header = Object.fromEntries(
    MEASURES.map((m, i) => [m, { dtype: "F32", shape, data_offsets: [4 * each * i, 4 * each * (i + 1)] }]),
  );
  const text = Buffer.from(JSON.stringify(header));
  const size = Buffer.alloc(8);
  size.writeBigUInt64LE(BigInt(text.length));
  const file = Buffer.concat([size, text, ...arrays]);
  writeFileSync(`${folder}/activations.safetensors`, file);
  const scan = {
    format_version: 1,
    tool: { name: "phineas", version: "made up" },
    model: { id: "made-up/values", revision: null, weights_sha256: "", layers, neurons_per_layer: neurons },
    settings: { dtype: "f32", device: "cpu", threads: 1 },
    arrays: { file: "activations.safetensors", sha256: createHash("sha256").update(file).digest("hex") },
    prompts: Array.from({ length: prompts }, (_, i) => ({ id: `p${i}`, label: "Made up", tokens: 9, mean_row: i })),
  };
  writeFileSync(`${folder}/scan.json`, JSON.stringify(scan));
}

/** The pixels of a screenshot, as [red, green, blue] at a point. */
export async function pixels(page, clip) {
  const image = await page.screenshot({ clip });
  const { width, height, bytes } = await page.evaluate(async (source) => {
    const picture = new Image();
    picture.src = source;
    await picture.decode();
    const canvas = new OffscreenCanvas(picture.width, picture.height);
    const context = canvas.getContext("2d");
    context.drawImage(picture, 0, 0);
    const { data } = context.getImageData(0, 0, picture.width, picture.height);
    const bytes = await new Promise((resolve) => {
      const reader = new FileReader();
      reader.onload = () => resolve(reader.result.split(",")[1]);
      reader.readAsDataURL(new Blob([data])); // Much faster than a list of numbers.
    });
    return { width: picture.width, height: picture.height, bytes };
  }, `data:image/png;base64,${image.toString("base64")}`);
  const data = Buffer.from(bytes, "base64");
  return {
    width,
    height,
    at: (x, y) => [...data.subarray(4 * (y * width + x), 4 * (y * width + x) + 3)],
    /** Every [x, y] with exactly this colour. */
    find: ([red, green, blue]) => {
      const found = [];
      for (let i = 0; i < data.length; i += 4) {
        if (data[i] === red && data[i + 1] === green && data[i + 2] === blue) {
          found.push([(i / 4) % width, Math.floor(i / 4 / width)]);
        }
      }
      return found;
    },
  };
}

/** Fixed seed, so a failure can be repeated. */
export function random(seed) {
  let state = seed;
  return () => {
    state = (state + 0x6d2b79f5) | 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
