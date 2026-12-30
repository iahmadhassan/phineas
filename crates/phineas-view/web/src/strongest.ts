import type { Grid } from "./grid.ts";

/**
 * When a pixel covers many neurons, the views show the strongest one, never an average.
 * To find it quickly, each sheet is stored with smaller copies of itself. A cell of a
 * copy holds the strongest value (largest absolute value, sign kept) of the up to four
 * cells below it.
 */
export interface Level {
  /** First row of this copy within a sheet's block of the array. */
  start: number;
  columns: number;
  rows: number;
}

export interface Pyramid {
  /** Each sheet's block has `width` columns and `height` rows. */
  width: number;
  height: number;
  levels: Level[];
  /** One block for each layer. */
  data: Float32Array<ArrayBuffer>;
}

export function levelsFor(grid: Grid): Level[] {
  let { columns, rows } = grid;
  const levels = [{ start: 0, columns, rows }];
  let start = rows;
  while (columns > 1 || rows > 1) {
    columns = Math.ceil(columns / 2);
    rows = Math.ceil(rows / 2);
    levels.push({ start, columns, rows });
    start += rows;
  }
  return levels;
}

/** Values that are not finite count as zero here. The page says how many there are. */
export function buildPyramid(values: Float32Array, grid: Grid, layers: number): Pyramid {
  const levels = levelsFor(grid);
  const width = grid.columns;
  const last = levels[levels.length - 1]!;
  const height = last.start + last.rows;
  const data = new Float32Array(width * height * layers);
  for (let layer = 0; layer < layers; layer++) {
    const block = layer * width * height;
    for (let neuron = 0; neuron < grid.neurons; neuron++) {
      const value = values[layer * grid.neurons + neuron]!;
      data[block + neuron] = Number.isFinite(value) ? value : 0;
    }
    for (let k = 1; k < levels.length; k++) {
      const [below, level] = [levels[k - 1]!, levels[k]!];
      for (let row = 0; row < below.rows; row++) {
        for (let column = 0; column < below.columns; column++) {
          const value = data[block + (below.start + row) * width + column]!;
          const at = block + (level.start + (row >> 1)) * width + (column >> 1);
          if (Math.abs(value) > Math.abs(data[at]!)) data[at] = value;
        }
      }
    }
  }
  return { width, height, levels, data };
}

/** The strongest neuron among the cells of a box on one sheet, both ends included. */
export function strongestIn(
  values: Float32Array,
  grid: Grid,
  layer: number,
  box: { left: number; right: number; top: number; bottom: number },
): number | null {
  let best: number | null = null;
  let size = -1;
  for (let row = Math.max(0, box.top); row <= Math.min(grid.rows - 1, box.bottom); row++) {
    for (let col = Math.max(0, box.left); col <= Math.min(grid.columns - 1, box.right); col++) {
      const neuron = row * grid.columns + col;
      if (neuron >= grid.neurons) break;
      const here = Math.abs(values[layer * grid.neurons + neuron]!);
      if (here > size) [best, size] = [neuron, here];
    }
  }
  return best;
}
