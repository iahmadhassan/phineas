/** Where each neuron sits on its sheet. The place is only its index, row by row. */
export interface Grid {
  neurons: number;
  columns: number;
  rows: number;
}

/**
 * A grid close to a square. It has no empty cells if the count allows that without
 * getting more than twice as tall as wide: 4,864 neurons give 64 columns and 76 rows.
 */
export function gridFor(neurons: number): Grid {
  const root = Math.max(1, Math.floor(Math.sqrt(neurons)));
  for (let columns = root; 2 * columns * columns >= neurons; columns--) {
    if (neurons % columns === 0) return { neurons, columns, rows: neurons / columns };
  }
  return { neurons, columns: root, rows: Math.ceil(neurons / root) };
}

/** The neuron at a cell, or null outside the grid and in the empty end of the last row. */
export function neuronAt(grid: Grid, column: number, row: number): number | null {
  if (column < 0 || row < 0 || column >= grid.columns || row >= grid.rows) return null;
  const neuron = row * grid.columns + column;
  return neuron < grid.neurons ? neuron : null;
}
