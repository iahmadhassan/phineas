import type { Grid } from "./grid.ts";
import { neuronAt } from "./grid.ts";
import { GLASS, MARK_FROM, TABLE, css, isBeyond, tableIndex } from "./scale.ts";
import type { Scale } from "./scale.ts";
import { FAINT } from "./stack.ts";
import { strongestIn } from "./strongest.ts";

export interface HeatmapPicture {
  values: Float32Array;
  layer: number;
  scale: Scale;
  faintBelow: number;
  chosen: number[];
  selected: number | null;
  hovered: number | null;
}

/** Room around the map, in CSS pixels, so that a mark on an edge neuron is drawn whole.
    A negative margin takes it back, so the page is laid out as if it were not there. */
export const ROOM = 11;

/** One layer as a flat map. It needs no WebGL, so it works when the 3D view cannot. */
export class Heatmap {
  readonly #canvas: HTMLCanvasElement;
  readonly #grid: Grid;
  /** Size of a cell in device pixels: whole, unless neurons are smaller than a pixel. */
  #cell = 1;
  #ratio = 1;
  /** {@link ROOM} in device pixels. */
  #room = 0;

  constructor(canvas: HTMLCanvasElement, grid: Grid) {
    this.#canvas = canvas;
    this.#grid = grid;
  }

  /** Fit into this many CSS pixels. */
  resize(width: number, height: number, ratio: number): void {
    const { columns, rows } = this.#grid;
    const fit = Math.min((width * ratio) / columns, (height * ratio) / rows);
    this.#cell = fit >= 1 ? Math.floor(fit) : fit;
    this.#ratio = ratio;
    this.#room = Math.ceil(ROOM * ratio);
    this.#canvas.width = Math.max(1, Math.round(columns * this.#cell)) + 2 * this.#room;
    this.#canvas.height = Math.max(1, Math.round(rows * this.#cell)) + 2 * this.#room;
    this.#canvas.style.width = `${this.#canvas.width / ratio}px`;
    this.#canvas.style.height = `${this.#canvas.height / ratio}px`;
    this.#canvas.style.margin = `${-this.#room / ratio}px`;
  }

  /** Height of a row in CSS pixels. */
  get rowHeight(): number {
    return this.#cell / this.#ratio;
  }

  /** Whether values beyond the range have a light mark at this size. */
  get hasMarks(): boolean {
    return this.#cell >= MARK_FROM;
  }

  /** The neuron at a point, in CSS pixels from the top left corner of the canvas. */
  pick(x: number, y: number, values: Float32Array, layer: number): number | null {
    const [column, row] = [x, y].map((at) => (at * this.#ratio - this.#room) / this.#cell) as [number, number];
    if (this.#cell >= 1) return neuronAt(this.#grid, Math.floor(column), Math.floor(row));
    return strongestIn(values, this.#grid, layer, this.#under(column, row));
  }

  draw(picture: HeatmapPicture): void {
    const context = this.#canvas.getContext("2d");
    if (!context) return;
    const room = this.#room;
    const [width, height] = [this.#canvas.width - 2 * room, this.#canvas.height - 2 * room];
    const { values, layer, scale, faintBelow } = picture;
    const [grid, cell] = [this.#grid, this.#cell];
    const image = context.createImageData(width, height);
    const pixels = new Uint32Array(image.data.buffer);
    pixels.fill(pack(GLASS));

    const colourOf = (value: number) => {
      const colour = TABLE[tableIndex(value, scale.limit)]!;
      const share = Math.abs(value) < faintBelow ? FAINT : 1;
      return pack(colour.map((c, i) => Math.round(GLASS[i]! + share * (c - GLASS[i]!))));
    };
    if (cell >= 1) {
      const gap = cell >= 5 ? 1 : 0;
      for (let neuron = 0; neuron < grid.neurons; neuron++) {
        const value = values[layer * grid.neurons + neuron]!;
        if (!Number.isFinite(value)) continue;
        const colour = colourOf(value);
        const left = (neuron % grid.columns) * cell;
        const top = Math.floor(neuron / grid.columns) * cell;
        for (let y = top; y < top + cell - gap; y++) {
          pixels.fill(colour, y * width + left, y * width + left + cell - gap);
        }
      }
    } else {
      // Several neurons share a pixel: show the strongest.
      for (let y = 0; y < height; y++) {
        for (let x = 0; x < width; x++) {
          const neuron = strongestIn(values, grid, layer, this.#under(x / cell, y / cell));
          if (neuron !== null) pixels[y * width + x] = colourOf(values[layer * grid.neurons + neuron]!);
        }
      }
    }
    context.clearRect(0, 0, this.#canvas.width, this.#canvas.height);
    context.fillStyle = EDGE;
    const line = Math.max(1, Math.round(this.#ratio));
    context.fillRect(room - line, room - line, width + 2 * line, height + 2 * line);
    context.putImageData(image, room, room);
    context.save();
    context.translate(room, room);
    if (this.hasMarks) this.#dots(context, picture);
    this.#marks(context, picture);
    context.restore();
  }

  #under(column: number, row: number) {
    const more = 1 / this.#cell - 1;
    const [left, top] = [Math.floor(column), Math.floor(row)];
    return { left, top, right: Math.floor(column + more), bottom: Math.floor(row + more) };
  }

  /** A light mark on neurons beyond the range, as in the 3D view. */
  #dots(context: CanvasRenderingContext2D, { values, layer, scale, faintBelow }: HeatmapPicture): void {
    context.fillStyle = "#f7f7f7";
    for (let neuron = 0; neuron < this.#grid.neurons; neuron++) {
      const value = values[layer * this.#grid.neurons + neuron]!;
      if (!isBeyond(value, scale) || Math.abs(value) < faintBelow) continue;
      const { x, y } = this.#centre(neuron);
      if (value > 0) {
        context.beginPath();
        context.arc(x, y, Math.max(1, 0.14 * this.#cell), 0, 2 * Math.PI);
        context.fill();
      } else {
        const [half, thick] = [Math.max(1.5, 0.22 * this.#cell), Math.max(1, 0.12 * this.#cell)];
        context.fillRect(x - half, y - thick / 2, 2 * half, thick);
      }
    }
  }

  #marks(context: CanvasRenderingContext2D, { chosen, selected, hovered }: HeatmapPicture): void {
    const [cell, ratio] = [this.#cell, this.#ratio];
    const stroke = (path: () => void, colour: string) => {
      for (const [style, line] of [["rgb(255 255 255 / 0.85)", 4], [colour, 1.75]] as const) {
        context.beginPath();
        path();
        context.strokeStyle = style;
        context.lineWidth = line * ratio;
        context.stroke();
      }
    };
    for (const neuron of chosen) {
      const { x, y } = this.#centre(neuron);
      const radius = Math.max(5.5 * ratio, 0.71 * cell + 2 * ratio);
      stroke(() => context.arc(x, y, radius, 0, 2 * Math.PI), css(MARKED));
    }
    if (hovered !== null && hovered !== selected) {
      const { x, y } = this.#centre(hovered);
      stroke(() => context.arc(x, y, Math.max(6 * ratio, 0.5 * cell + 4 * ratio), 0, 2 * Math.PI), INK);
    }
    if (selected !== null) {
      const { x, y } = this.#centre(selected);
      const half = Math.max(8 * ratio, 0.5 * cell + 5 * ratio);
      stroke(() => {
        for (const [sx, sy] of [[1, 1], [1, -1], [-1, 1], [-1, -1]] as const) {
          context.moveTo(x + sx * half, y + sy * half * 0.45);
          context.lineTo(x + sx * half, y + sy * half);
          context.lineTo(x + sx * half * 0.45, y + sy * half);
        }
      }, INK);
    }
  }

  #centre(neuron: number): { x: number; y: number } {
    const { columns } = this.#grid;
    const shift = this.#cell >= 5 ? 0.5 : 0;
    return {
      x: ((neuron % columns) + 0.5) * this.#cell - shift,
      y: (Math.floor(neuron / columns) + 0.5) * this.#cell - shift,
    };
  }
}

const INK = "#17212a";
/** The line around the map, as in the rest of the page. */
const EDGE = "#d2d9d8";
/** The ring around the chosen 117. */
const MARKED = [0, 120, 112] as const;

function pack(colour: readonly number[]): number {
  return (255 << 24) | (colour[2]! << 16) | (colour[1]! << 8) | colour[0]!;
}
