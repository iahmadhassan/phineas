/** Colour ranges, and the colours themselves. Both views and the legend use these. */

export type Colour = readonly [red: number, green: number, blue: number];

/** Absolute values in order, to answer questions about a whole array quickly. */
export class Sizes {
  readonly #sorted: Float32Array;
  /** How many values are not finite. They are left out. */
  readonly notFinite: number;

  /** Give the arrays of several frames to get one range that holds for all of them. */
  constructor(...arrays: Float32Array[]) {
    const all = new Float32Array(arrays.reduce((sum, a) => sum + a.length, 0));
    let count = 0;
    for (const array of arrays) {
      for (const value of array) if (Number.isFinite(value)) all[count++] = Math.abs(value);
    }
    this.notFinite = all.length - count;
    this.#sorted = all.subarray(0, count).sort();
  }

  get count(): number {
    return this.#sorted.length;
  }

  get largest(): number {
    return this.#sorted[this.count - 1] ?? 0;
  }

  /** The smallest size that at least this share of the values does not exceed. */
  covering(share: number): number {
    // Without the small step back, 0.7 * 10 = 7.000000000000001 would round up to 8.
    const place = Math.ceil(share * this.count - 1e-6);
    return this.#sorted[Math.min(this.count, Math.max(1, place)) - 1] ?? 0;
  }

  /** The size of the `n`th largest value. */
  nthLargest(n: number): number {
    return this.#sorted[Math.max(0, this.count - n)] ?? 0;
  }

  /** How many values are larger than `size`. */
  above(size: number): number {
    let [low, high] = [0, this.count];
    while (low < high) {
      const middle = (low + high) >> 1;
      if (this.#sorted[middle]! > size) high = middle;
      else low = middle + 1;
    }
    return this.count - low;
  }

  /** How many values are at least as large as `size`. */
  atLeast(size: number): number {
    let [low, high] = [0, this.count];
    while (low < high) {
      const middle = (low + high) >> 1;
      if (this.#sorted[middle]! >= size) high = middle;
      else low = middle + 1;
    }
    return this.count - low;
  }
}

/** The colours of one layer. */
export interface Scale {
  /** Signed values get two colours that meet at zero. */
  signed: boolean;
  /** The colours end here. Larger values are drawn as "beyond". */
  limit: number;
}

export function scaleFor(sizes: Sizes, signed: boolean, share: number): Scale {
  // If nearly every value is zero, the range would be empty.
  return { signed, limit: sizes.covering(share) || sizes.largest || 1 };
}

/** Clear glass: the background of both views, and the colour of zero. */
export const GLASS: Colour = [0xf4, 0xf6, 0xf5];

// Cresyl violet is the dye that shows neurons in brain sections. Orange is its opposite
// for negative values. Violet and orange stay apart for colour-blind readers.
const VIOLET = ["#f4f6f5", "#d6cdec", "#a994d8", "#8560bf", "#6236a0"];
const ORANGE = ["#f4f6f5", "#f2d6b1", "#e6ad66", "#cc8232", "#b0630f"];
const STOPS = [0, 0.15, 0.4, 0.7, 1];
/** Values beyond the range. Their cells also carry a light mark: a dot above zero, a minus
    sign below. */
const BEYOND: Record<"negative" | "positive", Colour> = {
  negative: [0x6b, 0x2e, 0x00],
  positive: [0x2a, 0x0a, 0x6a],
};

/** The smallest square, in pixels of the screen, that gets the light mark of a value beyond
    the range. On a smaller one, the mark would make it look like an empty box. */
export const MARK_FROM = 7;

/** Steps on each side of zero. */
const STEPS = 128;
/** Beyond negative, the range with zero in the middle, beyond positive. */
export const TABLE_SIZE = 2 * STEPS + 3;

function parse(hex: string): Colour {
  const n = Number.parseInt(hex.slice(1), 16);
  return [n >> 16, (n >> 8) & 255, n & 255];
}

function toLinear(channel: number): number {
  const c = channel / 255;
  return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
}

function fromLinear(channel: number): number {
  const c = Math.min(1, Math.max(0, channel));
  return Math.round(255 * (c <= 0.0031308 ? 12.92 * c : 1.055 * c ** (1 / 2.4) - 0.055));
}

/** OKLab, a colour space where equal steps look equal. https://bottosson.github.io/posts/oklab/ */
export function toOklab(colour: Colour): [number, number, number] {
  const [r, g, b] = [toLinear(colour[0]), toLinear(colour[1]), toLinear(colour[2])];
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  return [
    0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
  ];
}

function fromOklab([L, a, b]: [number, number, number]): Colour {
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  return [
    fromLinear(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s),
    fromLinear(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s),
    fromLinear(-0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s),
  ];
}

function ramp(colours: string[], t: number): Colour {
  let k = 1;
  while (k < STOPS.length - 1 && t > STOPS[k]!) k++;
  const [from, to] = [STOPS[k - 1]!, STOPS[k]!];
  const share = (t - from) / (to - from);
  const [a, b] = [toOklab(parse(colours[k - 1]!)), toOklab(parse(colours[k]!))];
  return fromOklab([
    a[0] + share * (b[0] - a[0]),
    a[1] + share * (b[1] - a[1]),
    a[2] + share * (b[2] - a[2]),
  ]);
}

/** Every colour that can be drawn, in the order of {@link TABLE_SIZE}. */
export const TABLE: readonly Colour[] = Array.from({ length: TABLE_SIZE }, (_, i) => {
  if (i === 0) return BEYOND.negative;
  if (i === TABLE_SIZE - 1) return BEYOND.positive;
  const step = i - 1 - STEPS;
  return step < 0 ? ramp(ORANGE, -step / STEPS) : ramp(VIOLET, step / STEPS);
});

/** The place of a value in {@link TABLE}. The shader works it out in the same way. */
export function tableIndex(value: number, limit: number): number {
  if (value > limit) return TABLE_SIZE - 1;
  if (value < -limit) return 0;
  return 1 + STEPS + Math.round((value / limit) * STEPS);
}

export function isBeyond(value: number, scale: Scale): boolean {
  return Number.isFinite(value) && Math.abs(value) > scale.limit;
}

/** How many values are beyond the range on one side of zero, and where the largest is. */
export function beyondOn(sign: 1 | -1, values: Float32Array, limit: number): { count: number; largest: number } {
  let [count, largest, size] = [0, -1, limit];
  for (const [i, value] of values.entries()) {
    if (sign * value <= limit || !Number.isFinite(value)) continue;
    count++;
    if (sign * value > size) [largest, size] = [i, sign * value];
  }
  return { count, largest };
}

export function css(colour: Colour): string {
  return `rgb(${colour.join(" ")})`;
}
