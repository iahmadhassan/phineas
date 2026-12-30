import assert from "node:assert/strict";
import { test } from "node:test";

import { exact, parseNeuron, short, standing } from "../src/format.ts";
import { gridFor, neuronAt } from "../src/grid.ts";
import { GLASS, Sizes, TABLE, TABLE_SIZE, scaleFor, tableIndex, toOklab } from "../src/scale.ts";
import type { Colour } from "../src/scale.ts";
import { buildPyramid, strongestIn } from "../src/strongest.ts";

/** Fixed seed, so a failure can be repeated. */
function random(seed: number): () => number {
  let state = seed;
  return () => {
    state = (state + 0x6d2b79f5) | 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

test("grids hold every neuron and stay close to a square", () => {
  assert.deepEqual(gridFor(4864), { neurons: 4864, columns: 64, rows: 76 });
  assert.deepEqual(gridFor(1), { neurons: 1, columns: 1, rows: 1 });
  assert.deepEqual(gridFor(10_000), { neurons: 10_000, columns: 100, rows: 100 });
  for (let n = 1; n < 3000; n++) {
    const grid = gridFor(n);
    assert.ok(grid.columns * grid.rows >= n && grid.columns * (grid.rows - 1) < n, `${n}`);
    assert.ok(grid.rows <= 2 * grid.columns + 1 && grid.columns <= grid.rows, `${n}`);
  }
  const prime = gridFor(4861);
  assert.equal(neuronAt(prime, 0, 0), 0);
  assert.equal(neuronAt(prime, prime.columns - 1, prime.rows - 1), null);
  assert.equal(neuronAt(prime, 4860 % prime.columns, Math.floor(4860 / prime.columns)), 4860);
});

test("a pyramid cell holds the strongest of the neurons under it", () => {
  const next = random(1);
  for (const neurons of [1, 2, 7, 12, 91, 128, 4861, 4864]) {
    const [grid, layers] = [gridFor(neurons), 3];
    const values = Float32Array.from({ length: layers * neurons }, () => next() ** 8 * 100 - 5);
    const pyramid = buildPyramid(values, grid, layers);
    for (let layer = 0; layer < layers; layer++) {
      for (const [k, level] of pyramid.levels.entries()) {
        for (let row = 0; row < level.rows; row++) {
          for (let column = 0; column < level.columns; column++) {
            const at = (layer * pyramid.height + level.start + row) * pyramid.width + column;
            const size = 2 ** k;
            const best = strongestIn(values, grid, layer, {
              left: column * size,
              right: (column + 1) * size - 1,
              top: row * size,
              bottom: (row + 1) * size - 1,
            });
            const expected = best === null ? 0 : values[layer * neurons + best]!;
            assert.equal(Math.abs(pyramid.data[at]!), Math.abs(expected));
          }
        }
      }
    }
  }
});

test("sizes give the same answers as counting one by one", () => {
  const next = random(2);
  const values = Float32Array.from({ length: 5000 }, () => Math.round((next() - 0.5) * 400) / 7);
  const sizes = new Sizes(values);
  const all = [...values].map(Math.abs).sort((a, b) => b - a);
  for (const share of [0.5, 0.7, 0.99, 0.995, 1]) {
    const limit = sizes.covering(share);
    const inside = all.filter((v) => v <= limit).length;
    assert.ok(inside >= share * 5000);
    assert.ok(all.filter((v) => v < limit).length < share * 5000, "a smaller limit is not enough");
    assert.equal(sizes.above(limit), 5000 - inside);
  }
  for (const n of [1, 2, 10, 777, 5000]) {
    assert.equal(sizes.nthLargest(n), all[n - 1]);
    assert.equal(sizes.atLeast(all[n - 1]!), all.filter((v) => v >= all[n - 1]!).length);
  }
  assert.equal(new Sizes(Float32Array.of(1, Number.NaN, -3, Number.POSITIVE_INFINITY)).notFinite, 2);
  assert.equal(new Sizes(Float32Array.of(1, -2), Float32Array.of(-9)).largest, 9);
  assert.equal(scaleFor(new Sizes(new Float32Array(8)), true, 0.995).limit, 1);
});

test("the table puts zero in the middle and extremes at the ends", () => {
  assert.deepEqual(TABLE[tableIndex(0, 2)], GLASS);
  assert.equal(tableIndex(2, 2), TABLE_SIZE - 2);
  assert.equal(tableIndex(-2, 2), 1);
  assert.equal(tableIndex(2.0001, 2), TABLE_SIZE - 1);
  assert.equal(tableIndex(-2.0001, 2), 0);
});

/** Machado, Oliveira and Fernandes (2009), complete colour blindness, in linear RGB. */
const BLIND = {
  protan: [0.152286, 1.052583, -0.204868, 0.114503, 0.786281, 0.099216, -0.003882, -0.048116, 1.051998],
  deutan: [0.367322, 0.860646, -0.227968, 0.280085, 0.672501, 0.047413, -0.01182, 0.04294, 0.968881],
  tritan: [1.255528, -0.076749, -0.178779, -0.078411, 0.930809, 0.147602, 0.004733, 0.691367, 0.3039],
};

function seen(colour: Colour, m: number[]): Colour {
  const linear = colour.map((c) => (c / 255 <= 0.04045 ? c / 255 / 12.92 : ((c / 255 + 0.055) / 1.055) ** 2.4));
  return [0, 1, 2].map((row) => {
    const sum = [0, 1, 2].reduce((s, col) => s + m[3 * row + col]! * linear[col]!, 0);
    const c = Math.min(1, Math.max(0, sum));
    return 255 * (c <= 0.0031308 ? 12.92 * c : 1.055 * c ** (1 / 2.4) - 0.055);
  }) as unknown as Colour;
}

test("colours can be read by colour-blind people", () => {
  const middle = (TABLE_SIZE - 1) / 2;
  for (const [name, matrix] of [["normal", [1, 0, 0, 0, 1, 0, 0, 0, 1]], ...Object.entries(BLIND)] as const) {
    const lab = TABLE.map((c) => toOklab(seen(c, matrix as number[])));
    for (let i = middle + 1; i < TABLE_SIZE - 1; i++) {
      assert.ok(lab[i]![0] < lab[i - 1]![0] + 1e-3, `${name}: violet darkens at ${i}`);
    }
    for (let i = middle - 1; i > 0; i--) {
      assert.ok(lab[i]![0] < lab[i + 1]![0] + 1e-3, `${name}: orange darkens at ${i}`);
    }
    for (const share of [0.3, 0.5, 0.75, 1]) {
      const step = Math.round(share * 128);
      const [a, b] = [lab[middle + step]!, lab[middle - step]!];
      const apart = 100 * Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
      assert.ok(apart > 10, `${name}: the signs differ by only ${apart.toFixed(1)} at ${share}`);
    }
    const distance = (i: number, j: number) => 100 * Math.hypot(...[0, 1, 2].map((k) => lab[i]![k]! - lab[j]![k]!));
    const last = TABLE_SIZE - 1;
    assert.ok(distance(0, last) > 18, `${name}: beyond the range, the signs still differ`);
    assert.ok(distance(0, 1) > 12 && distance(last, last - 1) > 12, `${name}: beyond differs from the end`);
  }
});

test("exact values read back as the same f32", () => {
  const next = random(3);
  const bits = new Uint32Array(1);
  const float = new Float32Array(bits.buffer);
  for (let i = 0; i < 20_000; i++) {
    bits[0] = next() * 2 ** 32;
    if (!Number.isFinite(float[0]!)) continue;
    assert.equal(Math.fround(Number(exact(float[0]!).replace("\u2212", "-"))), float[0]);
  }
  assert.equal(exact(Math.fround(0.1)), "0.1");
  assert.equal(exact(Math.fround(-30.195983)), "\u221230.195984");
  assert.equal(short(1554.808), "1,555");
  assert.equal(short(0.8362), "0.836");
  assert.equal(short(-18), "\u221218.0", "zeros at the end say how exact it is");
  assert.equal(short(999.9), "1,000");
});

test("the sentence about a neuron never claims too much", () => {
  assert.equal(standing(21_858, 116_736, "all"), "Stronger than 19% of all");
  assert.equal(standing(116_735, 116_736, "all"), "The strongest of all");
  assert.equal(standing(116_734, 116_736, "all"), "Stronger than 99.99% of all");
  assert.equal(standing(0, 116_736, "all"), "As weak as the weakest of all");
  assert.equal(standing(1, 116_736, "all"), "Among the weakest 1% of all");
  assert.equal(standing(0, 1, "all"), "As weak as the weakest of all", "one neuron has nothing to compare with");
  // In a tie at the top, nobody is the strongest.
  assert.equal(standing(98, 100, "all"), "Stronger than 98% of all");
  for (const count of [100, 4864, 116_736]) {
    for (let weaker = 0; weaker < count; weaker += Math.ceil(count / 5000)) {
      const share = (100 * weaker) / count;
      const said = /than ([\d.]+)%/.exec(standing(weaker, count, "all"))?.[1];
      if (said === undefined) assert.ok(weaker === count - 1 || share < 1, `${weaker} of ${count}`);
      else assert.ok(Number(said) < 100 && Math.abs(Number(said) - share) <= 0.5 && (share < 99 || Number(said) <= share));
    }
  }
});

test("a layer can have its own scale", () => {
  const values = Float32Array.from({ length: 2000 }, (_, i) => (i < 1000 ? i / 1000 : i - 1000));
  const limit = (from: number, to: number) => scaleFor(new Sizes(values.subarray(from, to)), false, 0.99).limit;
  assert.equal(limit(0, 1000), Math.fround(0.989));
  assert.equal(limit(1000, 2000), 989);
  assert.equal(limit(0, 2000), 979);
});

test("a search for a neuron", () => {
  assert.deepEqual(parseNeuron(" 3/2247 ", 24, 4864), { layer: 3, neuron: 2247 });
  assert.deepEqual(parseNeuron("23 4863", 24, 4864), { layer: 23, neuron: 4863 });
  assert.ok("problem" in parseNeuron("24/0", 24, 4864));
  assert.ok("problem" in parseNeuron("0/4864", 24, 4864));
  for (const text of ["", "3", "3/", "-1/2", "a/b", "3/2.5"]) {
    assert.ok("problem" in parseNeuron(text, 24, 4864), text);
  }
});
