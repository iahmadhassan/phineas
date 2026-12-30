/** The shortest decimal that reads back as exactly this f32. NumPy and Rust print the same digits. */
export function exact(value: number): string {
  if (!Number.isFinite(value)) return String(value);
  for (let digits = 1; digits < 9; digits++) {
    const text = value.toPrecision(digits);
    if (Math.fround(Number(text)) === value) return plain(text);
  }
  return plain(value.toPrecision(9));
}

/** Without an exponent, unless the number is very large or very small. */
function plain(text: string): string {
  const number = String(Number(text)).replace("e+", "e");
  return minus(number);
}

/** Three significant digits. Zeros at the end stay, because they say how exact it is. */
export function short(value: number): string {
  if (value === 0) return "0";
  const rounded = value.toPrecision(3);
  if (Math.abs(Number(rounded)) >= 1000) return minus(count(Math.round(value)));
  return minus(rounded);
}

export function count(value: number): string {
  return value.toLocaleString("en-GB");
}

export function percent(share: number): string {
  return `${(100 * share).toFixed(1)}%`;
}

function minus(text: string): string {
  return text.replace(/^-/, "\u2212");
}

/** Reads "3/2247", and also "3 2247", "3,2247" and "3:2247". */
export function parseNeuron(
  text: string,
  layers: number,
  neurons: number,
): { layer: number; neuron: number } | { problem: string } {
  const match = /^\s*(\d+)\s*[/,:\s]\s*(\d+)\s*$/.exec(text);
  if (!match) return { problem: "Type a layer and a neuron, for example 3/2247" };
  const [layer, neuron] = [Number(match[1]), Number(match[2])];
  if (layer >= layers) return { problem: `Layers go from 0 to ${layers - 1}` };
  if (neuron >= neurons) return { problem: `Neurons go from 0 to ${neurons - 1}` };
  return { layer, neuron };
}

/**
 * How a neuron compares with others, from how many of them are weaker. The sentence is
 * never rounded up to "100%", and never says "the strongest" of one that shares its place.
 */
export function standing(weaker: number, count: number, others: string): string {
  if (weaker === count - 1 && count > 1) return `The strongest of ${others}`;
  if (weaker === 0) return `As weak as the weakest of ${others}`;
  const share = (100 * weaker) / count;
  if (share < 1) return `Among the weakest 1% of ${others}`;
  if (share < 99) return `Stronger than ${Math.round(share)}% of ${others}`;
  const digits = share < 99.9 ? 10 : 100;
  return `Stronger than ${Math.floor(share * digits) / digits}% of ${others}`;
}
