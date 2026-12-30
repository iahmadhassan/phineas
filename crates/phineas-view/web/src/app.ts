import { Values, loadDescription, samePlace } from "./data.ts";
import type { Description, MeasureName } from "./data.ts";
import { count, exact, parseNeuron, percent, short } from "./format.ts";
import { gridFor } from "./grid.ts";
import { Heatmap } from "./heatmap.ts";
import { GLASS, Sizes, TABLE, TABLE_SIZE, beyondOn, css, scaleFor } from "./scale.ts";
import type { Scale } from "./scale.ts";
import { FAINT, Stack } from "./stack.ts";
import type { Look, Place } from "./stack.ts";

const NAMES: Record<MeasureName, { button: string; full: string }> = {
  mean_abs: { button: "Mean absolute", full: "Mean absolute activation over every token except the first" },
  mean: { button: "Mean", full: "Mean activation over every token except the first" },
  first: { button: "First token", full: "Activation at the first token" },
  last: { button: "Last token", full: "Activation at the last token" },
};

function find<T extends HTMLElement>(id: string): T {
  return document.getElementById(id) as T;
}

const tokens = (n: number) => `${count(n)} ${n === 1 ? "token" : "tokens"}`;

type Child = Node | string;

/** A new element. Text from a scan only ever goes in as text, never as HTML. */
function make(tag: string, attributes: Record<string, string> = {}, ...children: Child[]): HTMLElement {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) element.setAttribute(name, value);
  element.append(...children);
  return element;
}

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
    layer: 0,
    selected: null as Place | null,
    hovered: null as Place | null,
    top: null as number | null,
    only: false,
    showChosen: false,
    coverage: 0.995,
    heldLimit: null as number | null,
  };
  let values = new Float32Array(total);
  /** What `values` holds. All words describe this, because `state` is already ahead of it
      while a prompt loads, or when that fails. */
  let shown: { frame: number; measure: MeasureName; prompt: number } | null = null;
  let sizes = new Sizes(values);
  let scale: Scale = { signed: false, limit: 1 };
  const knownSizes = new WeakMap<Float32Array, Sizes>();

  const measureOf = (name: MeasureName) => about.measures.find((m) => m.name === name)!;
  const isDefined = (name: MeasureName, prompt: number) =>
    frames[state.frame]!.rows[about.measures.findIndex((m) => m.name === name)]![prompt] !== null;
  const faintBelow = () => (state.top === null ? 0 : sizes.nthLargest(state.top));
  const look = (): Look => ({
    scale,
    faintBelow: faintBelow(),
    only: state.only ? state.layer : null,
    selectedLayer: state.layer,
  });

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
      "The flat map on the right shows the same values and works without it. To get the 3D view, " +
        "turn on hardware acceleration in the browser's settings, or open this address in another browser.",
    );
    for (const id of ["reset", "only", "hint"]) find<HTMLInputElement>(id).toggleAttribute("disabled", true);
    find("hint").hidden = true;
  }

  const drawHeatmap = () =>
    heatmap.draw({
      values,
      layer: state.layer,
      scale,
      faintBelow: faintBelow(),
      chosen: state.showChosen ? chosen.filter((p) => p.layer === state.layer).map((p) => p.neuron) : [],
      selected: state.selected?.layer === state.layer ? state.selected.neuron : null,
      hovered: state.hovered?.layer === state.layer ? state.hovered.neuron : null,
    });

  // Layer numbers at the lower corner of each sheet, and the name of the selected neuron.
  const names = Array.from({ length: layers }, (_, i) => make("span", {}, String(i)));
  const pin = make("span", { class: "pin" });
  find("layer-names").append(...names, pin);
  const placeNames = () => {
    if (!stack) return;
    // Whichever lower corner is farther down the screen, so that names stay off the data.
    const [left, right] = [stack.project(0, 0, grid.rows), stack.project(0, grid.columns, grid.rows)];
    const { margin } = stack;
    const corner = right.y > left.y ? grid.columns + margin.x : -margin.x;
    const places = names.map((_, i) => stack.project(i, corner, grid.rows + margin.y));
    const inView = (x: number, room: number) => Math.min(view.clientWidth - room, Math.max(room, x));
    const near = (a: { x: number; y: number }, b: { x: number; y: number }, width: number) =>
      Math.abs(a.x - b.x) < width && Math.abs(a.y - b.y) < 15;
    let last = { x: -1e9, y: -1e9 };
    for (const [i, name] of names.entries()) {
      const at = places[i]!;
      const selected = i === state.layer;
      const crowded = near(at, last, 20) || near(at, places[state.layer]!, 38);
      name.className = selected ? "selected" : "";
      name.hidden = state.only ? !selected : crowded && !selected;
      if (name.hidden) continue;
      if (!selected) last = at;
      name.textContent = selected ? `Layer ${i}` : String(i);
      const x = selected ? inView(at.x, 36) : at.x;
      name.style.transform = `translate(${x.toFixed(1)}px, ${(at.y + 5).toFixed(1)}px) translateX(-50%)`;
    }
    const place = state.selected;
    pin.hidden = !place || (state.only && place.layer !== state.layer);
    if (place && !pin.hidden) {
      const at = stack.projectNeuron(place);
      pin.textContent = `${place.layer}/${place.neuron}`;
      // To the right of the neuron, or to the left if there is no room.
      const right = at.x + 16 + pin.offsetWidth < view.clientWidth;
      const x = right ? at.x + 16 : at.x - 16 - pin.offsetWidth;
      pin.style.transform = `translate(${x.toFixed(1)}px, ${(at.y - 7).toFixed(1)}px)`;
    }
  };
  if (stack) stack.onDraw = placeNames;

  // ---- Words ----

  const frame = frames[0]!;
  const model = frame.model.id ?? "Model from a local folder";
  document.title = `${model} in phineas`;
  find("model").textContent = model;
  find("size").textContent =
    `${count(layers)} layers of ${count(neurons)} MLP neurons` +
    (frame.model.revision ? `, model commit ${frame.model.revision.slice(0, 7)}` : "");
  find("place-note").textContent =
    `Neurons are in index order, ${grid.columns} to a row. Place in a sheet is only the index and has no ` +
    "natural meaning. Layers are in the order the model runs them.";

  const showLegend = () => {
    if (!shown) return;
    const measure = measureOf(shown.measure);
    const prompt = prompts[shown.prompt]!;
    find("legend-title").textContent =
      `${NAMES[shown.measure].full} (no unit), prompt ${prompt.id}` +
      (isDefined(state.preferred, shown.prompt) ? "" : ". This prompt has one token, so it has no mean");
    const ramp = find<HTMLCanvasElement>("ramp");
    const colours = TABLE.slice(measure.signed ? 1 : (TABLE_SIZE - 1) / 2, TABLE_SIZE - 1);
    ramp.width = colours.length;
    const context = ramp.getContext("2d")!;
    for (const [i, colour] of colours.entries()) {
      context.fillStyle = css(colour);
      context.fillRect(i, 0, 1, 1);
    }
    const limit = short(scale.limit);
    const half = short(scale.limit / 2);
    const ticks = measure.signed
      ? [`\u2212${limit}`, `\u2212${half}`, "0", half, limit]
      : ["0", short(scale.limit / 4), half, short(scale.limit * 0.75), limit];
    find("ticks").replaceChildren(...ticks.map((t) => make("span", {}, t)));

    const keys: HTMLElement[] = [];
    const key = (colour: string, words: string, mark: "dot" | "minus" | "plain") => {
      const swatch = make("span", { class: `swatch ${mark}` });
      swatch.style.background = colour;
      keys.push(make("li", {}, swatch, make("span", {}, words)));
    };
    for (const sign of measure.signed ? ([1, -1] as const) : ([1] as const)) {
      const beyond = beyondOn(sign, values, scale.limit);
      let words = `${sign > 0 ? "Above" : "Below"} ${short(sign * scale.limit)}: ${count(beyond.count)} neurons`;
      if (beyond.count > 0) {
        const [layer, neuron] = [Math.floor(beyond.largest / neurons), beyond.largest % neurons];
        words += `, as far as ${short(values[beyond.largest]!)} at ${layer}/${neuron}`;
      }
      key(css(TABLE[sign > 0 ? TABLE_SIZE - 1 : 0]!), words, sign > 0 ? "dot" : "minus");
    }
    if (state.top !== null) {
      const full = TABLE[TABLE_SIZE - 2]!;
      const faint = full.map((c, i) => Math.round(GLASS[i]! + FAINT * (c - GLASS[i]!)));
      key(css(faint as unknown as typeof full), `Faint: not in the top ${count(sizes.atLeast(faintBelow()))}, so not to scale`, "plain");
    }
    if (sizes.notFinite > 0) {
      keys.push(make("li", {}, `${count(sizes.notFinite)} values are not finite numbers and are drawn as zero`));
    }
    keys.push(
      make(
        "li",
        { class: "note" },
        "Where neurons overlap, the largest shows, whatever its sign. An activation is the number a neuron " +
          "passes on. Large does not mean important.",
      ),
    );
    find("keys").replaceChildren(...keys);
  };

  const showNeuron = () => {
    // Screen readers read out only the first part when it changes.
    const [head, more] = [find("neuron-head"), find("neuron-more")];
    const place = state.selected;
    if (!place || !shown) {
      head.replaceChildren(make("h2", {}, "No neuron selected"));
      more.replaceChildren(
        make("p", { class: "note" }, "Click one in either view, or type its layer and index in Find."),
      );
      return;
    }
    const at = place.layer * neurons + place.neuron;
    const value = values[at]!;
    const now = shown;
    const prompt = prompts[now.prompt]!;
    const info = frames[now.frame]!;
    const row = info.rows[about.measures.findIndex((m) => m.name === now.measure)]![now.prompt];
    const zoom = make("button", { type: "button" }, "Zoom to it in 3D") as HTMLButtonElement;
    zoom.disabled = stack === null;
    zoom.onclick = () => {
      // With the other sheets in the way, the view could end up at a stronger neuron.
      state.layer = place.layer;
      state.only = only.checked = true;
      refreshLook();
      stack?.zoomTo(place);
    };

    const list = make("dl");
    const item = (term: string, ...words: Child[]) => list.append(make("dt", {}, term), make("dd", {}, ...words));
    item("Prompt", `${prompt.id} (${prompt.label}, ${tokens(prompt.tokens)})`);
    item("Uncertainty", "Not available: a scan is a single run");
    // Break a long path after a slash, not in the middle of a name.
    const path = info.file.split("/").flatMap((part, i) => (i === 0 ? [part] : ["/", make("wbr"), part]));
    const entry = `${now.measure}[${row}, ${place.layer}, ${place.neuron}]`;
    item("Source", make("span", { id: "source" }, ...path, make("br"), entry));
    for (const { name } of about.measures) {
      if (name === now.measure) continue;
      const defined = isDefined(name, now.prompt);
      const cell = make("span", { "data-measure": name }, defined ? "" : "Undefined for one token");
      item(NAMES[name].button, cell);
      if (!defined) continue;
      void store.load(now.frame, name, now.prompt).then(
        (array) => (cell.textContent = exact(array[at]!)),
        () => (cell.textContent = "Could not be read"),
      );
    }
    const rank = sizes.above(Math.abs(value)) + 1;
    item("Rank", Number.isFinite(value) ? `${count(rank)} of ${count(total)} by absolute value` : "None: not a finite number");

    head.replaceChildren(
      make("h2", {}, `Layer ${place.layer}, neuron ${place.neuron}`),
      make("p", { class: "reading", id: "reading" }, exact(value)),
      make("p", { class: "note" }, NAMES[now.measure].full),
    );
    more.replaceChildren(zoom, list);
    if (chosen.some((p) => samePlace(p, place))) {
      list.before(make("p", {}, make("i", { class: "ring" }), " One of the chosen 117"));
    }
  };

  // ---- Keeping everything in step ----

  const refreshLook = () => {
    stack?.setLook(look());
    stack?.setMarks(state.showChosen ? chosen : [], state.selected);
    drawHeatmap();
    heatmapCanvas.setAttribute(
      "aria-label",
      `Map of layer ${state.layer}. Arrow keys move the selected neuron, Page Up and Page Down change the layer.`,
    );
    const layerInput = find<HTMLInputElement>("layer-number");
    layerInput.value = String(state.layer);
    find<HTMLButtonElement>("layer-down").disabled = state.layer === 0;
    find<HTMLButtonElement>("layer-up").disabled = state.layer === layers - 1;
  };

  const refreshScale = () => {
    if (!shown) return;
    scale = scaleFor(sizes, measureOf(shown.measure).signed, state.coverage);
    if (state.heldLimit !== null) scale = { ...scale, limit: state.heldLimit };
    refreshLook();
    showLegend();
  };

  let wanted = 0;
  const refreshValues = async () => {
    const mine = ++wanted;
    const { frame: at, measure, prompt } = state;
    const loaded = await store.load(at, measure, prompt);
    if (mine !== wanted) return; // Something else was picked in the meantime.
    values = loaded as Float32Array<ArrayBuffer>;
    shown = { frame: at, measure, prompt };
    sizes = knownSizes.get(values) ?? new Sizes(values);
    knownSizes.set(values, sizes);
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
      // The flat map still has the values from before, so set the controls back to them.
      state.prompt = shown.prompt;
      state.preferred = shown.measure;
      promptSelect.value = String(shown.prompt);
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
    if (place && place.layer !== state.layer) {
      state.layer = place.layer;
      if (state.only) stack?.faceLayer(place.layer);
    }
    refreshLook();
    showNeuron();
  };

  // ---- Pointing at neurons ----

  const tip = find("tip");
  const hover = (place: Place | null, event?: PointerEvent) => {
    if (!shown) return;
    if (!samePlace(place, state.hovered)) {
      state.hovered = place;
      stack?.hover(place);
      drawHeatmap();
    }
    tip.hidden = place === null;
    if (!place || !event) return;
    tip.textContent = `Layer ${place.layer}, neuron ${place.neuron}: ${exact(values[place.layer * neurons + place.neuron]!)}`;
    const left = Math.min(event.clientX + 14, innerWidth - tip.offsetWidth - 6);
    const top = event.clientY + 18 + tip.offsetHeight > innerHeight ? event.clientY - 30 : event.clientY + 18;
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
  const inStack = (e: PointerEvent) => {
    const box = stackCanvas.getBoundingClientRect();
    return stack?.pick(e.clientX - box.left, e.clientY - box.top) ?? null;
  };
  const inHeatmap = (e: PointerEvent): Place | null => {
    const box = heatmapCanvas.getBoundingClientRect();
    const neuron = heatmap.pick(e.clientX - box.left, e.clientY - box.top, values, state.layer);
    return neuron === null ? null : { layer: state.layer, neuron };
  };
  for (const [canvas, pick] of [[stackCanvas, inStack], [heatmapCanvas, inHeatmap]] as const) {
    canvas.addEventListener("pointermove", (e) => hover(e.buttons === 0 ? pick(e) : null, e));
    canvas.addEventListener("pointerleave", () => hover(null));
    // A click where there is no sheet clears the selection.
    onClick(canvas, (e) => select(pick(e)));
  }
  addEventListener("keydown", (e) => {
    if (e.key === "Escape" && state.selected) select(null);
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

  // ---- Controls ----

  const promptSelect = find<HTMLSelectElement>("prompt");
  promptSelect.append(
    ...prompts.map((p, i) => make("option", { value: String(i) }, `${p.id} (${p.label}, ${tokens(p.tokens)})`)),
  );
  promptSelect.onchange = () => {
    state.prompt = Number(promptSelect.value);
    offerMeasures();
    reload();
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
    find("measures").append(make("label", { title: NAMES[name].full }, radio, NAMES[name].button));
  }
  /** A kept range holds only for the kind of value that it was made for. */
  const useMeasure = (name: MeasureName) => {
    if (name === state.measure) return;
    state.measure = name;
    radios.get(name)!.checked = true;
    state.heldLimit = null;
    find<HTMLInputElement>("hold").checked = false;
  };
  /** A prompt with one token has no mean. Show a value that it does have, until the next
      prompt that has the one that was picked. */
  const offerMeasures = () => {
    for (const [name, radio] of radios) {
      radio.disabled = !isDefined(name, state.prompt);
      radio.parentElement!.title = radio.disabled ? "This prompt has one token, so it has no mean" : NAMES[name].full;
    }
    const defined = about.measures.map((m) => m.name).filter((name) => isDefined(name, state.prompt));
    useMeasure(defined.includes(state.preferred) ? state.preferred : defined[0]!);
  };

  const [topOn, topInput] = [find<HTMLInputElement>("top-on"), find<HTMLInputElement>("top")];
  topInput.max = String(total);
  const setTop = () => {
    const wantedTop = Math.min(total, Math.max(1, Math.round(Number(topInput.value)) || 1));
    state.top = topOn.checked ? wantedTop : null;
    refreshScale();
  };
  topOn.onchange = setTop;
  topInput.oninput = () => {
    topOn.checked = true;
    setTop();
  };
  topInput.onblur = () => {
    if (state.top !== null) topInput.value = String(state.top); // The number that is used.
  };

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

  find<HTMLSelectElement>("coverage").onchange = (event) => {
    state.coverage = Number((event.target as HTMLSelectElement).value);
    state.heldLimit = null;
    find<HTMLInputElement>("hold").checked = false;
    refreshScale();
  };
  find<HTMLInputElement>("hold").onchange = (event) => {
    state.heldLimit = (event.target as HTMLInputElement).checked ? scale.limit : null;
    refreshScale();
  };

  find("layer-down").onclick = () => setLayer(state.layer - 1);
  find("layer-up").onclick = () => setLayer(state.layer + 1);
  const layerNumber = find<HTMLInputElement>("layer-number");
  layerNumber.max = String(layers - 1);
  layerNumber.onchange = () => setLayer(Math.round(Number(layerNumber.value)) || 0);

  const only = find<HTMLInputElement>("only");
  only.onchange = () => {
    state.only = only.checked;
    if (state.only) stack?.faceLayer(state.layer);
    else stack?.overview();
    refreshLook();
  };
  find("reset").onclick = () => {
    if (state.only) stack?.faceLayer(state.layer);
    else stack?.overview();
  };

  const chosenOn = find<HTMLInputElement>("chosen-on");
  if (about.chosen) {
    find("evidence").append(...evidence(about, chosen.length, total));
    chosenOn.onchange = () => {
      state.showChosen = chosenOn.checked;
      find("evidence").hidden = !chosenOn.checked;
      refreshLook();
    };
  } else {
    chosenOn.disabled = true;
    find("chosen-field").title = "Only for a scan of Qwen/Qwen2.5-0.5B at the commit that the experiment used";
  }

  // ---- Sizes ----

  let first = true;
  const fit = () => {
    const ratio = devicePixelRatio;
    const side = find("side");
    const room = side.clientWidth - 40 - 34;
    heatmap.resize(room, Math.max(380, innerHeight - 480), ratio);
    drawHeatmap();
    const every = Math.max(1, Math.ceil(grid.rows / 8));
    const cell = heatmap.rowHeight;
    find("rows").replaceChildren(
      ...Array.from({ length: Math.ceil(grid.rows / every) }, (_, i) => {
        const tick = make("span", {}, String(i * every * grid.columns));
        tick.style.top = `${(i * every + 0.5) * cell - 6}px`;
        return tick;
      }),
    );
    stack?.resize(view.clientWidth, view.clientHeight, ratio);
    if (first) stack?.overview(false);
    first = false;
  };
  new ResizeObserver(fit).observe(view);
  addEventListener("resize", fit);
  fit();

  offerMeasures();
  showNeuron();
  await refreshValues();
}

/** What the experiment found, and what it does not show. They always appear together. */
function evidence(about: Description, size: number, total: number): HTMLElement[] {
  const { held_out: result, source } = about.chosen!;
  const task = (name: string) => result.tasks.find((t) => t.task === name)!;
  const [sums, subtraction] = [task("sums"), task("subtraction")];
  const { value, low, high } = result.sums_net_drop;
  const groups = result.random_groups;
  const head = ["", "None off", `These ${size} off`, `Another ${size} off`, `Mean of ${groups} random`, "Lowest of those"];
  const rows = result.tasks.map((t) =>
    make(
      "tr",
      {},
      make("th", { scope: "row" }, t.name),
      ...[t.before, t.chosen_off, t.other_group_off, t.random_mean, t.random_lowest].map((n) =>
        make("td", {}, percent(n)),
      ),
    ),
  );
  const limits = [
    `It is not only about addition. Subtraction fell from ${percent(subtraction.before)} to ${percent(subtraction.chosen_off)}.`,
    `They are not the only ones. Another ${size}, picked for being strong on sums, took them to ${percent(sums.other_group_off)}.`,
    "Random groups write much less at the point where the model gives its answer, so beating them was easier than it looks.",
    "It covers one model and two-digit numbers only.",
    "It shows what is lost without these neurons, not what they do.",
  ];
  return [
    make("h2", {}, make("i", { class: "ring" }), ` The chosen ${size}`),
    make(
      "p",
      {},
      `From the two-digit addition experiment: ${size} of ${count(total)} neurons, chosen on other prompts, then ` +
        "switched off for the held-out questions. Share answered correctly:",
    ),
    make(
      "table",
      {},
      make("thead", {}, make("tr", {}, ...head.map((h) => make("th", { scope: "col" }, h)))),
      make("tbody", {}, ...rows),
    ),
    make(
      "p",
      {},
      `Beyond what random groups do on average, sums lost ${percent(value)} of their starting accuracy ` +
        `(95% interval ${percent(low)} to ${percent(high)}).`,
    ),
    make("h3", {}, "Limits of this result"),
    make("ul", {}, ...limits.map((l) => make("li", {}, l))),
    make(
      "p",
      { class: "note" },
      "The colours show this scan's values, not the experiment. The middle of a ring has the colour of that neuron. " +
        `The numbers above are from ${source} in the phineas repository.`,
    ),
  ];
}

start().catch((error: unknown) => {
  showProblem("The scan cannot be shown.", error instanceof Error ? error.message : String(error));
});
