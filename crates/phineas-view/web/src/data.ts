import type { Place } from "./stack.ts";

/** What `/data/scan.json` holds. The Rust side is `Description` in `src/scan.rs`. */
export interface Description {
  layers: number;
  neurons_per_layer: number;
  measures: { name: MeasureName; signed: boolean; needs_two_tokens: boolean }[];
  /** The text is null if phineas was started without the prompts file. */
  prompts: { id: string; label: string; tokens: number; text: string | null }[];
  /** Recordings of the same neurons on the same prompts. One today. */
  frames: Frame[];
  chosen: Chosen | null;
}

export type MeasureName = "mean_abs" | "mean" | "first" | "last";

export interface Frame {
  model: { id: string | null; revision: string | null; weights_sha256: string };
  tool: { version?: string };
  settings: { device?: string; gpu?: { name?: string }; dtype?: string };
  file: string;
  /** For each measure, the row of each prompt in its array, or null if undefined. */
  rows: (number | null)[][];
}

export interface Chosen {
  source: string;
  held_out: {
    random_groups: number;
    sums_net_drop: { value: number; low: number; high: number };
    tasks: {
      task: string;
      name: string;
      before: number;
      chosen_off: number;
      other_group_off: number;
      random_mean: number;
      random_lowest: number;
    }[];
  };
  neurons: [layer: number, neuron: number][];
}

const STOPPED =
  "phineas is no longer answering. If you stopped it, run the command again and open the new address.";
/** Arrays kept in memory. One of this model is 0.5 MB. */
const KEPT = 32;

async function get(path: string): Promise<Response> {
  let response: Response;
  try {
    response = await fetch(path);
  } catch {
    throw new Error(STOPPED);
  }
  if (!response.ok) throw new Error(`phineas could not read the scan: ${await response.text()}`);
  return response;
}

export async function loadDescription(): Promise<Description> {
  return (await get("data/scan.json")).json() as Promise<Description>;
}

/** Fetches arrays, and keeps the latest ones. */
export class Values {
  readonly #kept = new Map<string, Promise<Float32Array>>();
  readonly #expected: number;

  constructor(description: Description) {
    this.#expected = description.layers * description.neurons_per_layer;
  }

  static key(frame: number, measure: MeasureName, prompt: number): string {
    return `${frame}/${measure}/${prompt}`;
  }

  load(frame: number, measure: MeasureName, prompt: number): Promise<Float32Array> {
    const key = Values.key(frame, measure, prompt);
    const kept = this.#kept.get(key);
    const values = kept ?? this.#fetch(key);
    this.#kept.delete(key);
    this.#kept.set(key, values);
    values.catch(() => this.#kept.delete(key));
    for (const oldest of this.#kept.keys()) {
      if (this.#kept.size <= KEPT) break;
      this.#kept.delete(oldest);
    }
    return values;
  }

  async #fetch(key: string): Promise<Float32Array> {
    const bytes = await (await get(`data/values/${key}`)).arrayBuffer();
    if (bytes.byteLength !== 4 * this.#expected) throw new Error("phineas sent an incomplete array.");
    // The file is little-endian, and so is every computer that runs a browser today.
    return new Float32Array(bytes);
  }
}

export function samePlace(a: Place | null, b: Place | null): boolean {
  return a?.layer === b?.layer && a?.neuron === b?.neuron;
}
