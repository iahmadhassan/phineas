import { Values, loadDescription, samePlace } from "./data.ts";
import type { MeasureName } from "./data.ts";
import { find, make } from "./dom.ts";
import type { Child } from "./dom.ts";
import { evidence } from "./evidence.ts";
import { count, exact, parseNeuron, short, standing } from "./format.ts";
import { gridFor } from "./grid.ts";
import { Guide, guideWasSeen } from "./guide.ts";
import { Heatmap } from "./heatmap.ts";
import { GLASS, Sizes, TABLE, TABLE_SIZE, beyondOn, css, scaleFor } from "./scale.ts";
import { FAINT, SPREAD, Stack } from "./stack.ts";
import type { Look, Place } from "./stack.ts";
import { WORDS } from "./words.ts";

interface Box {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

const lowerFirst = (text: string) => text.charAt(0).toLowerCase() + text.slice(1);

function showProblem(title: string, more: string): void {
  const problem = find("problem");
  problem.replaceChildren(make("p", {}, title), make("p", {}, more));
  problem.hidden = false;
}

async function start(): Promise<void> {
  const about = await loadDescription();
  const { layers, neurons_per_layer: neurons, prompts, frames } = about;
  const grid = gridFor(neurons);
  const total = layers * neurons;
  const store = new Values(about);
  const chosen: Place[] = (about.chosen?.neurons ?? []).map(([layer, neuron]) => ({ layer, neuron }));

  const state = {
    frame: 0,
    prompt: 0,
    measure: "mean_abs" as MeasureName,
    /** What the person picked. A prompt with one token may not have it. */
    preferred: "mean_abs" as MeasureName,
    layer: Math.floor(layers / 2),
    selected: null as Place | null,
    hovered: null as Place | null,
    top: null as number | null,
    only: false,
    showChosen: false,
    /** One scale for the model, or one for each layer. */
    compare: "model" as "model" | "layer",
    coverage: 0.995,
    /** A scale that is kept, and the prompt that it was made for. */
    held: null as { limits: Float32Array; prompt: number } | null,
  };
  let values = new Float32Array(total);
  /** What `values` holds. All words describe this, because `state` is already ahead of it
      while a prompt loads, or when that fails. */
  let shown: { frame: number; measure: MeasureName; prompt: number } | null = null;
  let sizes = new Sizes(values);
  /** Where the colours of each layer end. */
  let limits = new Float32Array(layers).fill(1);
  const knownSizes = new WeakMap<Float32Array, { all: Sizes; layers: (Sizes | undefined)[] }>();

  const measureOf = (name: MeasureName) => about.measures.find((m) => m.name === name)!;
  const isDefined = (name: MeasureName, prompt: number) =>
    frames[state.frame]!.rows[about.measures.findIndex((m) => m.name === name)]![prompt] !== null;
  const signed = () => measureOf(shown?.measure ?? state.measure).signed;
  const faintBelow = () => (state.top === null ? 0 : sizes.nthLargest(state.top));
  const look = (): Look => ({
    signed: signed(),
    limits,
    faintBelow: faintBelow(),
    only: state.only ? state.layer : null,
    selectedLayer: state.layer,
  });
  const valueAt = ({ layer, neuron }: Place) => values[layer * neurons + neuron]!;
  const ofLayer = (layer: number) => values.subarray(layer * neurons, (layer + 1) * neurons);
  const sizesOf = (layer: number): Sizes => {
    const known = knownSizes.get(values)!;
    return (known.layers[layer] ??= new Sizes(ofLayer(layer)));
  };
  /** How many values are strictly weaker than this one. */
  const weakerThan = (all: Sizes, value: number) => all.count - all.atLeast(Math.abs(value));

  // ---- The two views ----

  const heatmapCanvas = find<HTMLCanvasElement>("heatmap");
  const heatmap = new Heatmap(heatmapCanvas, grid);
  const view = find("view");
  const stackCanvas = find<HTMLCanvasElement>("stack");
  let stack: Stack | null = null;
  try {
    stack = new Stack(stackCanvas, grid, layers, look());
  } catch (error) {
    const own = error instanceof Error && error.message.startsWith("This model");
    showProblem(
      own ? error.message : "The 3D view needs WebGL 2, and this browser has it turned off or does not support it.",
      "The flat view on the right shows the same values and works without it. To get the 3D view, " +
        "turn on hardware acceleration in the browser's settings, or open this address in another browser.",
    );
    for (const id of ["reset", "only", "spread"]) find<HTMLInputElement>(id).disabled = true;
    find("hint").hidden = true;
  }

  const drawHeatmap = () =>
    heatmap.draw({
      values,
      layer: state.layer,
      scale: { signed: signed(), limit: limits[state.layer]! },
      faintBelow: faintBelow(),
      chosen: state.showChosen ? chosen.filter((p) => p.layer === state.layer).map((p) => p.neuron) : [],
      selected: state.selected?.layer === state.layer ? state.selected.neuron : null,
      hovered: state.hovered?.layer === state.layer ? state.hovered.neuron : null,
    });

  // Layer numbers at the lower corner of each sheet, and the direction of the text. Each
  // one hides when it would cover a neuron, for example after somebody turned the view.
  const names = Array.from({ length: layers }, (_, i) => make("span", {}, i === 0 ? "Layer 0" : String(i)));
  const direction = find("direction") as unknown as SVGElement;
  const [textIn, answerOut] = [make("span", { class: "end" }, "Text goes in"), make("span", { class: "end" }, "Answer comes out")];
  find("labels").append(...names, textIn, answerOut);
  type Point = { x: number; y: number };
  const overlap = (a: Box, b: Box) => a.left <= b.right && b.left <= a.right && a.top <= b.bottom && b.top <= a.bottom;
  // This runs for every picture while a person turns the stack. Reading a size right after a
  // change makes the browser lay out the page again, so each label is measured only once, and
  // the page is changed only at the end, and only where something is different.
  const labelSizes = new Map<string, { width: number; height: number }>();
  const labelSize = (label: HTMLElement) => {
    const key = `${label.className} ${label.textContent}`;
    let size = labelSizes.get(key);
    if (!size) {
      label.hidden = false;
      size = { width: label.offsetWidth, height: label.offsetHeight };
      labelSizes.set(key, size);
    }
    return size;
  };
  /** Put a label at its place, or hide it. */
  const show = (label: HTMLElement, box: Box | null) => {
    if (label.hidden !== (box === null)) label.hidden = box === null;
    if (!box) return;
    const place = `translate(${box.left.toFixed(1)}px, ${box.top.toFixed(1)}px)`;
    if (label.style.transform !== place) label.style.transform = place;
  };
  let legendHasMarks = false;
  const placeLabels = () => {
    if (!stack) return;
    if (legendHasMarks !== (stack.hasMarks || heatmap.hasMarks)) showLegend();
    const { clientWidth: wide, clientHeight: high } = view;
    /** The first of these places for the middle of a label where it is inside the view and
        covers no neuron and no other label. Gives its edges, or null if none is free. */
    const free = (label: HTMLElement, places: ((width: number, height: number) => Point)[], taken: Box[]): Box | null => {
      const { width, height } = labelSize(label);
      for (const place of places) {
        const { x, y } = place(width, height);
        const box = { left: x - width / 2, top: y - height / 2, right: x + width / 2, bottom: y + height / 2 };
        const outside = box.left < 8 || box.top < 0 || box.right > wide - 8 || box.bottom > high;
        if (!outside && !taken.some((t) => overlap(t, box)) && !stack!.covers(box)) return box;
      }
      return null;
    };
    // The direction of the text on the screen, and the outer side of the stack: a right
    // angle to it, and downwards.
    const middles = [0, layers - 1].map((layer) => stack.project(layer, grid.columns / 2, grid.rows / 2));
    const [first, last] = [middles[0]!, middles[1]!];
    const length = Math.hypot(last.x - first.x, last.y - first.y);
    const along = length > 0 ? { x: (last.x - first.x) / length, y: (last.y - first.y) / length } : { x: 1, y: 0 };
    const out = along.x >= 0 ? { x: -along.y, y: along.x } : { x: along.y, y: -along.x };
    /** How far a box reaches from its middle in a direction. */
    const reach = (towards: Point, width: number, height: number) => (Math.abs(towards.x) * width + Math.abs(towards.y) * height) / 2;
    const move = (from: Point, towards: Point, by: number) => ({ x: from.x + towards.x * by, y: from.y + towards.y * by });
    // Whichever lower corner of a sheet is farther out. A label beyond it covers no sheet.
    const { margin } = stack;
    const corners = [-margin.x, grid.columns + margin.x].map((column) => (layer: number) => stack.project(layer, column, grid.rows + margin.y));
    const [left, right] = corners.map((corner) => corner(0).x * out.x + corner(0).y * out.y);
    const corner = corners[right! > left! ? 1 : 0]!;
    // The selected layer first, then as many others as have room.
    const taken: Box[] = [];
    const found = new Map<HTMLElement, Box | null>();
    const [gap, digits] = [5, { width: 15, height: 16 }];
    for (const i of [state.layer, ...names.keys()]) {
      const name = names[i]!;
      if (i === state.layer && found.has(name)) continue;
      const className = i === state.layer ? "selected" : "";
      if (name.className !== className) name.className = className;
      // All numbers are in one row, also the selected one, which is a little wider.
      const beyond = (width: number, height: number) => move(corner(i), out, gap + reach(out, i === 0 ? width : digits.width, height));
      // The digit of "Layer 0" is where the other digits are, and the word is on its free side.
      const word = (width: number, height: number) => {
        const { x, y } = move(corner(i), out, gap + reach(out, digits.width, height));
        return { x: x + (along.x >= 0 ? -1 : 1) * (width / 2 - 4), y };
      };
      // With one sheet on the screen, the title says which it is.
      const box = state.only ? null : free(name, i === 0 ? [word, beyond] : [beyond], taken);
      if (box) taken.push(box);
      found.set(name, box);
    }
    // The line is beyond the layer numbers, and its ends say what comes in and goes out.
    const drop = gap + 2 * reach(out, digits.width, digits.height) + 4;
    const [from, to] = [move(corner(0), out, drop), move(corner(layers - 1), out, drop)];
    const end = (label: HTMLElement, at: Point, away: number) => {
      const lineAt = (x: number) => {
        const share = Math.min(1, Math.max(0, (x - from.x) / (to.x - from.x || 1)));
        return from.y + share * (to.y - from.y);
      };
      // Under the line, and moved sideways if the edge of the view is near.
      const under = (width: number, height: number) => {
        const x = Math.min(wide - width / 2 - 12, Math.max(width / 2 + 12, at.x));
        return { x, y: Math.max(lineAt(x - width / 2), lineAt(x + width / 2)) + 6 + height / 2 };
      };
      const outer = (width: number, height: number) => move(at, out, 6 + reach(out, width, height));
      const ahead = (width: number, height: number) => move(at, along, away * (8 + reach(along, width, height)));
      const box = free(label, Math.abs(along.y) < 0.8 ? [under, outer, ahead] : [outer, ahead], taken);
      if (box) taken.push(box);
      found.set(label, box);
      return box !== null;
    };
    const inView = ({ x, y }: Point) => x >= 4 && y >= 4 && x <= wide - 4 && y <= high - 4;
    const fits = !state.only && length > 60 && inView(from) && inView(to) && end(textIn, from, -1) && end(answerOut, to, 1);
    for (const label of [...names, textIn, answerOut]) {
      show(label, (fits || (label !== textIn && label !== answerOut) ? found.get(label) : null) ?? null);
    }
    direction.toggleAttribute("hidden", !fits);
    if (fits) {
      const wing = (side: number) =>
        `M${to.x} ${to.y}l${-7 * along.x - side * 4 * along.y} ${-7 * along.y + side * 4 * along.x}`;
      // Where the line goes up steeply, "Layer 0" reaches over its start.
      const start = Math.abs(along.y) < 0.8 ? from : move(from, along, 12);
      direction.firstElementChild!.setAttribute("d", `M${start.x} ${start.y}L${to.x} ${to.y}${wing(1)}${wing(-1)}`);
    }
    const at = state.selected && stack.projectNeuron(state.selected);
    stackCanvas.dataset["selected"] = at ? `${at.x},${at.y}` : "";
    guide.place();
  };

  // ---- Words ----

  find("order").textContent = `In number order, ${grid.columns} in a row. Place has no other meaning.`;
  const frame = frames[0]!;
  const model = frame.model.id ?? "Model from a local folder";
  document.title = `${model} in phineas`;
  find("model").textContent = model;
  find("size").textContent =
    `${count(layers)} layers of ${count(neurons)} neurons` +
    (frame.model.revision ? `, model commit ${frame.model.revision.slice(0, 7)}` : "");

  const showPrompt = () => {
    const { text, tokens: n } = prompts[state.prompt]!;
    const [box, all] = [find("prompt-text"), find("prompt-all")];
    box.textContent = text ?? "The scan does not hold the text. To see it, start phineas with --prompts and the file that was scanned.";
    box.classList.toggle("missing", text === null);
    box.classList.remove("all");
    all.setAttribute("aria-expanded", "false");
    all.textContent = "Show all";
    all.hidden = box.scrollHeight <= box.clientHeight + 1;
    find("prompt-size").textContent = n === 1 ? "1 token, a piece of text that a model reads" : `${count(n)} tokens, the pieces that a model reads`;
  };

  const showTitle = () => {
    if (!shown) return;
    const { title } = WORDS[shown.measure];
    const across = state.compare === "model";
    const where = state.only ? `${across ? "Layer" : "Within layer"} ${state.layer}: ` : across ? "" : "Within each layer: ";
    find("title").textContent = where ? where + lowerFirst(title) : title;
    find("subtitle").textContent = state.only
      ? `Each square is a neuron. ${across ? "All layers share one colour scale." : "Colours cannot be compared between layers."}`
      : across
        ? "Each sheet is a layer, each square a neuron. All share one colour scale."
        : "Each sheet is a layer with its own scale. Colours cannot be compared between layers.";
    find("layer-title").textContent = `Layer ${state.layer}, flat view`;
    find("only-words").textContent = `Only layer ${state.layer}`;
  };

  const showLegend = () => {
    if (!shown) return;
    const { name, technical } = WORDS[shown.measure];
    const within = state.compare === "layer";
    find("legend-title").replaceChildren(
      make("strong", {}, within ? `${name} in layer ${state.layer}` : name),
      make("span", { class: "quiet" }, ` ${technical}, no unit`),
      make("span", { id: "legend-scope" }, state.held
          ? `Scale kept from ${prompts[state.held.prompt]!.id}`
          : within
            ? "Each layer has its own numbers"
            : "One scale for the whole model"),
    );
    const ramp = find<HTMLCanvasElement>("ramp");
    const colours = TABLE.slice(signed() ? 1 : (TABLE_SIZE - 1) / 2, TABLE_SIZE - 1);
    ramp.width = colours.length;
    const context = ramp.getContext("2d")!;
    for (const [i, colour] of colours.entries()) {
      context.fillStyle = css(colour);
      context.fillRect(i, 0, 1, 1);
    }
    const spans = (id: string, words: string[]) => find(id).replaceChildren(...words.map((w) => make("span", {}, w)));
    const limit = limits[state.layer]!;
    const half = short(limit / 2);
    spans("ends", signed() ? ["Negative", "Zero", "Positive"] : ["Weak", "Strong"]);
    spans(
      "ticks",
      signed() ? [`\u2212${short(limit)}`, `\u2212${half}`, "0", half, short(limit)] : ["0", half, short(limit)],
    );

    legendHasMarks = (stack?.hasMarks ?? false) || heatmap.hasMarks;
    const keys: HTMLElement[] = [];
    const key = (colour: string, mark: "dot" | "minus" | "plain", title: string, more: string) => {
      const swatch = make("span", { class: `swatch ${mark}` });
      swatch.style.background = colour;
      keys.push(make("li", {}, swatch, make("span", {}, `${title}: `, make("span", { class: "quiet" }, more))));
    };
    for (const sign of signed() ? ([1, -1] as const) : ([1] as const)) {
      const beyond = beyondOn(sign, within ? ofLayer(state.layer) : values, limit);
      const where = signed() ? (sign > 0 ? "Above the scale" : "Below the scale") : "Off the scale";
      const most = beyond.count > 0 ? short((within ? ofLayer(state.layer) : values)[beyond.largest]!) : "";
      const many = `${count(beyond.count)} ${beyond.count === 1 ? "neuron" : "neurons"}`;
      key(css(TABLE[sign > 0 ? TABLE_SIZE - 1 : 0]!), !legendHasMarks ? "plain" : sign > 0 ? "dot" : "minus", where, most ? `${many}, ${sign > 0 ? "up" : "down"} to ${most}` : many);
    }
    const top = sizes.atLeast(faintBelow());
    if (state.top !== null && top < sizes.count) {
      const full = TABLE[TABLE_SIZE - 2]!;
      const faint = full.map((c, i) => Math.round(GLASS[i]! + FAINT * (c - GLASS[i]!)));
      key(css(faint as unknown as typeof full), "plain", "Faint", `not in the top ${count(top)} of the whole model`);
    }
    if (state.showChosen) {
      const here = chosen.filter((p) => p.layer === state.layer).length;
      const more = make("span", { class: "quiet" }, `${here || "none"} in layer ${state.layer}`);
      keys.push(make("li", {}, make("i", { class: "ring" }), make("span", {}, `The chosen ${chosen.length}: `, more)));
    }
    if (sizes.notFinite > 0) {
      keys.push(make("li", {}, `${count(sizes.notFinite)} values are not finite numbers and are drawn as zero`));
    }
    find("keys").replaceChildren(...keys);
    find("caution").textContent =
      (within ? "Do not compare colours between layers. " : "") +
      `Strong does not mean important${signed() ? ", and negative does not mean bad" : ""}.`;
  };

  const ringed = (place: Place) => {
    const isChosen = chosen.some((p) => samePlace(p, place));
    const words = `${isChosen ? "One" : "Not one"} of the ${chosen.length}`;
    return make("span", { id: "ringed" }, ...(isChosen ? [make("i", { class: "ring" }), " "] : []), words);
  };

  const showNeuron = () => {
    // Screen readers read out only the first part when it changes.
    const [head, more] = [find("neuron-head"), find("neuron-more")];
    const place = state.selected;
    if (!shown) return;
    if (!place) {
      head.replaceChildren(make("h2", {}, "No neuron selected"));
      const strongest = make("button", { type: "button", id: "strongest" }, "Select the strongest neuron") as HTMLButtonElement;
      strongest.onclick = () => {
        const first = state.only ? state.layer * neurons : 0;
        let best = -1;
        for (let i = first; i < (state.only ? first + neurons : total); i++) {
          if (Number.isFinite(values[i]!) && (best < 0 || Math.abs(values[i]!) > Math.abs(values[best]!))) best = i;
        }
        if (best >= 0) select({ layer: Math.floor(best / neurons), neuron: best % neurons });
      };
      more.replaceChildren(make("p", { class: "quiet" }, "Click any square to read its value, or start here:"), strongest);
      return;
    }
    const at = place.layer * neurons + place.neuron;
    const value = values[at]!;
    const now = shown;
    const prompt = prompts[now.prompt]!;
    const info = frames[now.frame]!;
    const row = info.rows[about.measures.findIndex((m) => m.name === now.measure)]![now.prompt];
    const finite = Number.isFinite(value);

    const zoom = make("button", { type: "button", id: "zoom" }, "Zoom in 3D") as HTMLButtonElement;
    zoom.disabled = stack === null;
    zoom.onclick = () => {
      // With the other sheets in the way, the view could end up at a stronger neuron.
      state.layer = place.layer;
      state.only = only.checked = true;
      refreshLook();
      stack?.zoomTo(place);
    };
    const digits = exact(value);
    const copy = make("button", { type: "button", id: "copy", class: "plain" }, "Copy") as HTMLButtonElement;
    copy.onclick = async () => {
      try {
        await navigator.clipboard.writeText(digits.replace("\u2212", "-"));
        copy.textContent = "Copied";
      } catch {
        getSelection()?.selectAllChildren(find("exact")); // Ready for the person to copy.
        copy.textContent = "Selected";
      }
      setTimeout(() => (copy.textContent = "Copy"), 1500);
    };

    head.replaceChildren(
      make("h2", {}, `Layer ${place.layer}, neuron ${place.neuron}`),
      make("p", { class: "quiet", id: "elsewhere" }, "Not on the layer that is shown"),
      make(
        "p",
        { class: "lead", id: "standing" },
        finite
          ? standing(weakerThan(sizes, value), sizes.count, "all neurons for this prompt")
          : "Not a finite number, so it cannot be compared",
      ),
      make(
        "p",
        { id: "value" },
        make("strong", { id: "rounded" }, finite ? short(value) : String(value)),
        make("span", { class: "quiet" }, WORDS[now.measure].name.toLowerCase()),
        ...(state.showChosen ? [ringed(place)] : []),
      ),
    );

    const [list, others] = [make("dl"), make("dl")];
    const item = (to: HTMLElement, term: string, ...words: Child[]) => to.append(make("dt", {}, term), make("dd", {}, ...words));
    item(list, "Exact value", make("span", { id: "exact" }, digits), copy);
    if (finite) {
      const layer = sizesOf(place.layer);
      item(list, `In layer ${place.layer}`, make("span", { id: "standing-layer" }, standing(weakerThan(layer, value), layer.count, "this layer").toLowerCase()));
    }
    for (const { name } of about.measures) {
      if (name === now.measure) continue;
      const defined = isDefined(name, now.prompt);
      const cell = make("span", { "data-measure": name }, defined ? "" : "none, the prompt has one token");
      item(others, WORDS[name].name, cell);
      if (!defined) continue;
      void store.load(now.frame, name, now.prompt).then(
        (array) => {
          cell.textContent = short(array[at]!);
          cell.title = `Exactly ${exact(array[at]!)}`;
          cell.dataset["exact"] = exact(array[at]!);
        },
        () => (cell.textContent = "could not be read"),
      );
    }
    // Break a long path after a slash, not in the middle of a name.
    const path = info.file.split("/").slice(-2).flatMap((part, i) => (i === 0 ? [part] : ["/", make("wbr"), part]));
    const entry = `${now.measure}[${row}, ${place.layer}, ${place.neuron}]`;
    const origin = make(
      "p",
      { class: "quiet", id: "origin" },
      `Prompt ${prompt.id}. A scan is a single run, so there is no uncertainty to show. Source: `,
      make("span", { id: "source", title: info.file }, ...path, " ", make("wbr"), entry),
    );
    more.replaceChildren(zoom, list, origin, others);
    showElsewhere();
  };

  // ---- Keeping everything in step ----

  const showElsewhere = () => {
    const note = document.getElementById("elsewhere");
    if (note) note.hidden = state.selected?.layer === state.layer;
  };

  const refreshLook = () => {
    stack?.setLook(look());
    stack?.setMarks(state.showChosen ? chosen : [], state.selected);
    drawHeatmap();
    heatmapCanvas.setAttribute(
      "aria-label",
      `Flat view of layer ${state.layer}. Arrow keys move the selected neuron, Page Up and Page Down change the layer.`,
    );
    find<HTMLInputElement>("layer-number").value = String(state.layer);
    find<HTMLButtonElement>("layer-down").disabled = state.layer === 0;
    find<HTMLButtonElement>("layer-up").disabled = state.layer === layers - 1;
    find<HTMLInputElement>("spread").disabled = state.only || !stack;
    showTitle();
    showLegend();
    showElsewhere();
  };

  const refreshScale = () => {
    if (!shown) return;
    if (state.held) {
      limits = state.held.limits as Float32Array<ArrayBuffer>;
    } else {
      const limitOf = (of: Sizes) => scaleFor(of, signed(), state.coverage).limit;
      limits =
        state.compare === "model"
          ? new Float32Array(layers).fill(limitOf(sizes))
          : Float32Array.from({ length: layers }, (_, layer) => limitOf(sizesOf(layer)));
    }
    refreshLook();
  };

  let wanted = 0;
  const refreshValues = async () => {
    const mine = ++wanted;
    const { frame: at, measure, prompt } = state;
    const slow = setTimeout(() => {
      if (mine === wanted) find("subtitle").textContent = `Loading the values of ${prompts[prompt]!.id}`;
    }, 300);
    const loaded = await store.load(at, measure, prompt).finally(() => clearTimeout(slow));
    if (mine !== wanted) return; // Something else was picked in the meantime.
    values = loaded as Float32Array<ArrayBuffer>;
    shown = { frame: at, measure, prompt };
    find("see").dataset["shown"] = Values.key(at, measure, prompt);
    const other = document.getElementById("colours-of");
    if (other) other.textContent = `The colours still show the prompt ${prompts[prompt]!.id}, not the experiment.`;
    if (!knownSizes.has(values)) knownSizes.set(values, { all: new Sizes(values), layers: [] });
    sizes = knownSizes.get(values)!.all;
    if (stack) find("problem").hidden = true; // From an earlier try.
    stack?.show(Values.key(at, measure, prompt), values);
    refreshScale();
    showNeuron();
  };
  const reload = () =>
    void refreshValues().catch((error: unknown) => {
      const title = `Prompt ${prompts[state.prompt]!.id} could not be loaded.`;
      showProblem(title, error instanceof Error ? error.message : String(error));
      if (!shown) return;
      // The flat view still has the values from before, so set the controls back to them.
      state.prompt = shown.prompt;
      state.preferred = shown.measure;
      promptSelect.value = String(shown.prompt);
      showPrompt();
      offerMeasures();
      refreshScale();
    });

  const setLayer = (layer: number) => {
    state.layer = Math.min(layers - 1, Math.max(0, layer));
    if (state.only) stack?.faceLayer(state.layer);
    refreshLook();
  };
  const select = (place: Place | null) => {
    if (!shown) return; // There is no value to show yet.
    state.selected = place;
    // The search must not name another neuron than the one that is selected.
    const searched = parseNeuron(findInput.value, layers, neurons);
    if (!("problem" in searched) && !samePlace(searched, place)) findInput.value = "";
    if (place && place.layer !== state.layer) {
      state.layer = place.layer;
      if (state.only) stack?.faceLayer(place.layer);
    }
    refreshLook();
    showNeuron();
  };

  // ---- Pointing at neurons ----

  const tip = find("tip");
  const hover = (place: Place | null, sheet: number | null = null, event?: PointerEvent) => {
    if (!shown) return;
    if (!samePlace(place, state.hovered) || sheet !== null) {
      state.hovered = place;
      drawHeatmap();
    }
    stack?.hover(place, place?.layer ?? sheet);
    tip.hidden = place === null && sheet === null;
    if (tip.hidden || !event) return;
    find("tip-name").textContent = place ? `Layer ${place.layer}, neuron ${place.neuron}` : `Layer ${sheet}`;
    const value = place && valueAt(place);
    find("tip-value").textContent =
      value === null
        ? `${count(neurons)} neurons`
        : Number.isFinite(value)
          ? `${short(value)}, ${lowerFirst(standing(weakerThan(sizes, value), sizes.count, "all neurons"))}`
          : String(value);
    const left = Math.min(event.clientX + 14, innerWidth - tip.offsetWidth - 6);
    const below = event.clientY + 20 + tip.offsetHeight < innerHeight;
    const top = below ? event.clientY + 20 : event.clientY - tip.offsetHeight - 12;
    tip.style.transform = `translate(${left}px, ${top}px)`;
  };

  /** Calls back on a click, but not at the end of a drag. */
  const onClick = (canvas: HTMLElement, act: (event: PointerEvent) => void) => {
    let from: { x: number; y: number } | null = null;
    canvas.addEventListener("pointerdown", (e) => {
      from = e.button === 0 && e.isPrimary ? { x: e.clientX, y: e.clientY } : null;
    });
    canvas.addEventListener("pointerup", (e) => {
      if (from && Math.hypot(e.clientX - from.x, e.clientY - from.y) < 4) act(e);
      from = null;
    });
  };
  const within = (canvas: HTMLElement, e: PointerEvent): [number, number] => {
    const box = canvas.getBoundingClientRect();
    return [e.clientX - box.left, e.clientY - box.top];
  };
  const inStack = (e: PointerEvent) => stack?.pick(...within(stackCanvas, e)) ?? null;
  const sheetInStack = (e: PointerEvent) => stack?.sheetAt(...within(stackCanvas, e)) ?? null;
  const inHeatmap = (e: PointerEvent): Place | null => {
    const neuron = heatmap.pick(...within(heatmapCanvas, e), values, state.layer);
    return neuron === null ? null : { layer: state.layer, neuron };
  };
  stackCanvas.addEventListener("pointermove", (e) => {
    const place = e.buttons === 0 ? inStack(e) : null;
    hover(place, place || e.buttons !== 0 ? null : sheetInStack(e), e);
  });
  heatmapCanvas.addEventListener("pointermove", (e) => hover(e.buttons === 0 ? inHeatmap(e) : null, null, e));
  for (const canvas of [stackCanvas, heatmapCanvas]) canvas.addEventListener("pointerleave", () => hover(null));
  onClick(stackCanvas, (e) => {
    const place = inStack(e);
    const sheet = place ? null : sheetInStack(e);
    if (sheet === null) select(place); // A click beside the stack clears the selection.
    else setLayer(sheet);
  });
  onClick(heatmapCanvas, (e) => select(inHeatmap(e)));
  addEventListener("keydown", (e) => {
    if (reference.open) return;
    const typing = e.target instanceof HTMLInputElement && e.target.type !== "checkbox" && e.target.type !== "radio";
    if (e.key === "Escape" && state.selected) select(null);
    if (e.key === "/" && !typing) {
      e.preventDefault();
      findInput.select();
    }
  });
  heatmapCanvas.addEventListener("keydown", (e) => {
    const step = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -grid.columns, ArrowDown: grid.columns }[e.key];
    const sheet = { PageUp: -1, PageDown: 1 }[e.key];
    if (step === undefined && sheet === undefined) return;
    e.preventDefault();
    const now = state.selected?.layer === state.layer ? state.selected.neuron : null;
    const layer = Math.min(layers - 1, Math.max(0, state.layer + (sheet ?? 0)));
    const next = now === null ? 0 : now + (step ?? 0);
    if (next >= 0 && next < neurons) select({ layer, neuron: next });
  });

  // ---- Choosing what to show ----

  const promptSelect = find<HTMLSelectElement>("prompt");
  promptSelect.append(...prompts.map((p, i) => make("option", { value: String(i) }, `${p.id} (${p.label})`)));
  promptSelect.onchange = () => {
    state.prompt = Number(promptSelect.value);
    showPrompt();
    offerMeasures();
    reload();
  };
  const promptAll = find("prompt-all");
  promptAll.onclick = () => {
    const all = find("prompt-text").classList.toggle("all");
    promptAll.setAttribute("aria-expanded", String(all));
    promptAll.textContent = all ? "Show less" : "Show all";
  };

  const radios = new Map<MeasureName, HTMLInputElement>();
  for (const { name } of about.measures) {
    const radio = make("input", { type: "radio", name: "measure", value: name }) as HTMLInputElement;
    radio.checked = name === state.measure;
    radio.onchange = () => {
      state.preferred = name;
      useMeasure(name);
      reload();
    };
    radios.set(name, radio);
    const words = make("span", {}, WORDS[name].name, make("small", {}, WORDS[name].technical));
    find("measures").append(make("label", { class: "choice" }, radio, words));
  }
  const hold = find<HTMLInputElement>("hold");
  const coverage = find<HTMLSelectElement>("coverage");
  const release = () => {
    state.held = null;
    hold.checked = false;
    coverage.disabled = false;
  };
  /** A kept scale holds only for the kind of value that it was made for. */
  const useMeasure = (name: MeasureName) => {
    if (name === state.measure) return;
    state.measure = name;
    radios.get(name)!.checked = true;
    release();
  };
  /** A prompt with one token has no mean. Show a value that it does have, until the next
      prompt that has the one that was picked. */
  const offerMeasures = () => {
    for (const [name, radio] of radios) {
      radio.disabled = !isDefined(name, state.prompt);
      radio.parentElement!.querySelector("small")!.textContent = radio.disabled
        ? "none, the prompt has one token"
        : WORDS[name].technical;
    }
    const defined = about.measures.map((m) => m.name).filter((name) => isDefined(name, state.prompt));
    useMeasure(defined.includes(state.preferred) ? state.preferred : defined[0]!);
  };

  const [topOn, topInput] = [find<HTMLInputElement>("top-on"), find<HTMLInputElement>("top")];
  topInput.max = String(total);
  topInput.value = String(Math.min(1000, total));
  const setTop = () => {
    const wantedTop = Math.min(total, Math.max(1, Math.round(Number(topInput.value)) || 1));
    state.top = topOn.checked ? wantedTop : null;
    refreshScale();
  };
  topOn.onchange = setTop;
  topInput.oninput = () => {
    if (topInput.value === "") return; // Somebody is about to type another number.
    topOn.checked = true;
    setTop();
  };
  topInput.onblur = () => {
    topInput.value = String(state.top ?? Math.min(1000, total)); // The number that is used.
  };

  for (const radio of document.querySelectorAll<HTMLInputElement>("input[name=compare]")) {
    radio.onchange = () => {
      state.compare = radio.value as typeof state.compare;
      release();
      refreshScale();
    };
  }
  coverage.onchange = () => {
    state.coverage = Number(coverage.value);
    release();
    refreshScale();
  };
  hold.onchange = () => {
    state.held = hold.checked && shown ? { limits: limits.slice(), prompt: shown.prompt } : null;
    coverage.disabled = state.held !== null; // It is not true for a scale of another prompt.
    refreshScale();
  };

  const chosenOn = find<HTMLInputElement>("chosen-on");
  if (about.chosen) {
    find("experiment-help").textContent = `What failed without ${chosen.length} of the neurons?`;
    const [lead, ...rest] = evidence(about);
    find("evidence").append(lead!, make("p", { class: "quiet", id: "colours-of" }), ...rest);
    chosenOn.onchange = () => {
      state.showChosen = chosenOn.checked;
      find("evidence").hidden = !chosenOn.checked;
      // The result must be on the screen together with the rings.
      if (chosenOn.checked) find("experiment").scrollIntoView({ block: "nearest" });
      refreshLook();
      showNeuron();
    };
  } else {
    chosenOn.disabled = true;
    find("experiment-help").textContent = "It tested another model, Qwen2.5-0.5B, so it says nothing about this one.";
  }

  // ---- Moving around ----

  const [findInput, findProblem] = [find<HTMLInputElement>("find"), find("find-problem")];
  find<HTMLFormElement>("find-form").onsubmit = (event) => {
    event.preventDefault();
    const found = parseNeuron(findInput.value, layers, neurons);
    const problem = "problem" in found ? found.problem : null;
    findProblem.textContent = problem;
    findProblem.hidden = problem === null;
    findInput.setAttribute("aria-invalid", String(problem !== null));
    if (!("problem" in found)) select(found);
  };
  findInput.oninput = () => {
    findProblem.hidden = true;
    findInput.removeAttribute("aria-invalid");
  };

  find("layer-down").onclick = () => setLayer(state.layer - 1);
  find("layer-up").onclick = () => setLayer(state.layer + 1);
  const layerNumber = find<HTMLInputElement>("layer-number");
  layerNumber.max = String(layers - 1);
  layerNumber.onchange = () => setLayer(Math.round(Number(layerNumber.value)) || 0);

  const only = find<HTMLInputElement>("only");
  const reset = () => {
    if (state.only) stack?.faceLayer(state.layer);
    else stack?.overview();
  };
  only.onchange = () => {
    state.only = only.checked;
    reset();
    refreshLook();
  };
  const spread = find<HTMLInputElement>("spread");
  /** Squared, so that the useful small distances get more of the slider. */
  const widths = () => SPREAD.least + (SPREAD.most - SPREAD.least) * (Number(spread.value) / 100) ** 2;
  const startSpread = Math.round(100 * Math.sqrt((SPREAD.start - SPREAD.least) / (SPREAD.most - SPREAD.least)));
  spread.value = String(startSpread);
  spread.oninput = () => stack?.spread(widths());
  find("reset").onclick = () => {
    spread.value = String(startSpread);
    stack?.spread(widths());
    reset();
  };

  // ---- Explaining ----

  const reference = find<HTMLDialogElement>("reference");
  find("reference-values").append(
    ...about.measures.flatMap(({ name }) => [
      make("dt", {}, WORDS[name].name),
      make("dd", {}, `${WORDS[name].technical.charAt(0).toUpperCase()}${WORDS[name].technical.slice(1)}`),
    ]),
  );
  const boxAround = (points: { x: number; y: number }[]) => {
    const { left, top } = view.getBoundingClientRect();
    const [xs, ys] = [points.map((p) => p.x), points.map((p) => p.y)];
    const [x, y] = [Math.min(...xs), Math.min(...ys)];
    return new DOMRect(left + x, top + y, Math.max(...xs) - x, Math.max(...ys) - y);
  };
  const guide = new Guide([
    {
      title: "A sheet is one layer",
      text: `The model has ${count(layers)}. Text goes in at layer 0, and the answer comes out after the last.`,
      side: "below",
      framed: false,
      part: view,
      target: () => {
        if (!stack) return view.getBoundingClientRect();
        const corners = [[0, 0], [grid.columns, 0], [grid.columns, grid.rows], [0, grid.rows]] as const;
        return boxAround(corners.map(([column, row]) => stack.project(state.layer, column, row)));
      },
    },
    {
      title: "A square is one neuron",
      text: "This is the same layer seen from the front. Click a square to read its value.",
      side: "below",
      framed: true,
      part: heatmapCanvas,
      target: () => {
        const { x, y, width, height } = heatmapCanvas.getBoundingClientRect();
        return new DOMRect(x + 11, y + 11, width - 22, height - 22);
      },
    },
    {
      title: "Darker is stronger",
      text: "The legend gives the numbers. Strong does not mean important.",
      side: "above",
      framed: true,
      part: find("legend"),
      target: () => find("legend").getBoundingClientRect(),
    },
  ]);
  if (stack) stack.onDraw = placeLabels;
  find("help").onclick = () => {
    if (guide.isOpen) guide.close();
    reference.showModal();
    find("reference-text").scrollTop = 0;
  };
  reference.addEventListener("click", (e) => {
    if (e.target === reference) reference.close(); // Outside the text.
  });
  find("again").onclick = () => {
    reference.close();
    if (state.only) {
      state.only = only.checked = false;
      refreshLook();
    }
    stack?.overview(false);
    guide.start();
  };

  // ---- Sizes ----

  // On a narrow window, or at 200% zoom, the picture comes first and what it says second.
  const narrow = matchMedia("(max-width: 1100px)");
  const arrange = () => {
    const choose = find("choose");
    if (narrow.matches) choose.parentElement!.append(choose);
    else choose.parentElement!.prepend(choose);
  };
  narrow.onchange = arrange;
  arrange();
  // There, the wheel moves the page. Pinching still zooms, which browsers report with Ctrl.
  view.addEventListener("wheel", (e) => narrow.matches && !e.ctrlKey && e.stopPropagation(), { capture: true, passive: true });

  let first = true;
  const fit = () => {
    labelSizes.clear(); // The browser's zoom changes them too.
    const ratio = devicePixelRatio;
    const side = find("map").clientWidth - find("rows").offsetWidth;
    heatmap.resize(side, Math.max(380, innerHeight - 330), ratio);
    drawHeatmap();
    const every = Math.max(1, Math.ceil(grid.rows / 8));
    const cell = heatmap.rowHeight;
    find("rows").replaceChildren(
      ...Array.from({ length: Math.ceil(grid.rows / every) }, (_, i) => {
        const tick = make("span", {}, String(i * every * grid.columns));
        tick.style.top = `${(i * every + 0.5) * cell - 8}px`;
        return tick;
      }),
    );
    stack?.resize(view.clientWidth, view.clientHeight, ratio);
    if (first) stack?.overview(false);
    first = false;
    guide.place();
  };
  new ResizeObserver(fit).observe(view);
  addEventListener("resize", fit);
  fit();

  offerMeasures();
  showPrompt();
  void document.fonts.ready.then(() => {
    showPrompt(); // Its height decides about "Show all".
    labelSizes.clear();
    stack?.redraw();
  });
  await refreshValues();
  if (!guideWasSeen()) requestAnimationFrame(() => guide.start());
}

start().catch((error: unknown) => {
  showProblem("The scan cannot be shown.", error instanceof Error ? error.message : String(error));
});
