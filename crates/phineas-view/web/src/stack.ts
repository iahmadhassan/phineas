import {
  BufferAttribute,
  Color,
  CustomBlending,
  DataArrayTexture,
  DataTexture,
  DoubleSide,
  FloatType,
  GLSL3,
  InstancedBufferAttribute,
  InstancedBufferGeometry,
  Mesh,
  NearestFilter,
  OneFactor,
  OneMinusSrcAlphaFactor,
  OrthographicCamera,
  RawShaderMaterial,
  RedFormat,
  RGBAFormat,
  Scene,
  Spherical,
  SRGBColorSpace,
  UnsignedByteType,
  Vector2,
  Vector3,
  WebGLRenderer,
} from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";

import type { Grid } from "./grid.ts";
import { GLASS, MARK_FROM, TABLE, TABLE_SIZE, isBeyond, tableIndex } from "./scale.ts";
import { MARK_FRAGMENT, MARK_VERTEX, SHEET_FRAGMENT, SHEET_VERTEX } from "./shaders.ts";
import { buildPyramid, levelsFor, strongestIn } from "./strongest.ts";

export interface Place {
  layer: number;
  neuron: number;
}

/** Everything about how the neurons look, apart from the camera. */
export interface Look {
  signed: boolean;
  /** Where the colours of each layer end. All the same, to compare across the model. */
  limits: Float32Array;
  /** Neurons smaller than this are drawn faint. Zero draws all of them fully. */
  faintBelow: number;
  /** Draw only this layer, or null for all. */
  only: number | null;
  selectedLayer: number;
}

interface Pose {
  target: Vector3;
  /** Direction from the target to the camera. */
  polar: number;
  azimuth: number;
  /** Pixels for each cell. */
  zoom: number;
}

/** How strongly a faint neuron is drawn. The heatmap uses the same share. */
export const FAINT = 0.2;

const MARK = { chosen: 0, selected: 1, hovered: 2 } as const;
/** Room around the neurons of a sheet, up to the edge of the glass: this share of its
    longer side, and at least this many pixels, so that the edge never covers a neuron. */
const MARGIN = { share: 0.027, pixels: 3 };
/** Farther than any part of a stack of this size, so nothing is cut off. */
const FAR = 1e5;
const FLIGHT_MS = 450;
/** Free pixels around the stack: a line at the top, and room for the layer numbers and the
    direction of the text under the lowest corner. */
const ROOM = { side: 28, top: 20, bottom: 78 };
/** Distance between two sheets, in widths of a sheet: closest, at the start, farthest. */
export const SPREAD = { least: 0.08, start: 0.3, most: 1.3 };
/** Arrays kept on the graphics card, so that switching back and forth is instant. */
const KEPT = 12;

/**
 * The layers as flat sheets in 3D.
 *
 * Sheets are clear, and a pixel shows the strongest of all the neurons behind it, on any
 * sheet. Microscopists call this a maximum intensity projection. Every colour can then be
 * read from the legend, because two neurons never mix.
 *
 * All neurons are drawn in one call: one rectangle for each sheet, with the values in a
 * texture. Where a neuron is depends only on its layer and index, never on the values,
 * so any number of recordings can be shown one after another without anything moving.
 */
export class Stack {
  readonly canvas: HTMLCanvasElement;
  readonly controls: OrbitControls;
  /** Called after every drawn picture. */
  onDraw: () => void = () => {};

  readonly #grid: Grid;
  readonly #layers: number;
  /** Distance between two sheets, in cells. */
  #gap: number;
  readonly #limits: DataTexture;
  #hoveredLayer: number | null = null;
  readonly #renderer: WebGLRenderer;
  readonly #scene = new Scene();
  readonly #camera = new OrthographicCamera(-1, 1, 1, -1, -FAR, FAR);
  readonly #sheets: Mesh<InstancedBufferGeometry, RawShaderMaterial>;
  readonly #marks: Mesh<InstancedBufferGeometry, RawShaderMaterial>;
  readonly #textures = new Map<string, DataArrayTexture>();
  #values: Float32Array;
  #look: Look;
  #chosen: Place[] = [];
  #selected: Place | null = null;
  #hovered: Place | null = null;
  #width = 1;
  #height = 1;
  #requested = 0;
  #flight = 0;
  /** What the camera shows as a whole. Null once the person has moved it. */
  #framed: ((fly: boolean) => void) | null = null;
  /** Whether the whole stack is on the screen, and stays there while a person turns it. */
  #whole = false;
  /** Where the camera was before the last movement, while a person holds it. */
  #before: Pose | null = null;

  /** Throws if the browser has no WebGL 2, or cannot hold this many neurons. */
  constructor(canvas: HTMLCanvasElement, grid: Grid, layers: number, look: Look) {
    this.canvas = canvas;
    this.#grid = grid;
    this.#layers = layers;
    this.#gap = Math.max(1, grid.columns * SPREAD.start);
    this.#look = look;
    this.#values = new Float32Array(layers * grid.neurons);

    this.#renderer = new WebGLRenderer({ canvas, antialias: true, powerPreference: "high-performance" });
    const gl = this.#renderer.getContext() as WebGL2RenderingContext;
    const levels = levelsFor(grid);
    const last = levels[levels.length - 1]!;
    const tooLarge =
      layers > gl.getParameter(gl.MAX_ARRAY_TEXTURE_LAYERS) ||
      last.start + last.rows > gl.getParameter(gl.MAX_TEXTURE_SIZE);
    if (tooLarge) {
      this.#renderer.dispose();
      throw new Error("This model has more neurons than this browser can draw in 3D.");
    }

    const table = new Uint8Array(TABLE.flatMap((colour) => [...colour, 255]));
    const colours = new DataTexture(table, TABLE_SIZE, 1, RGBAFormat, UnsignedByteType);
    colours.needsUpdate = true;
    this.#limits = new DataTexture(new Float32Array(layers), layers, 1, RedFormat, FloatType);
    const glass = new Vector3(...GLASS).divideScalar(255);
    this.#renderer.setClearColor(new Color().setRGB(glass.x, glass.y, glass.z, SRGBColorSpace), 1);
    const quad = () => {
      const geometry = new InstancedBufferGeometry();
      // Not shared: when one geometry is disposed, three.js frees the buffers of its
      // attributes, and the other geometry would then draw nothing.
      const corners = new Float32Array([0, 0, 1, 0, 1, 1, 0, 1]);
      geometry.setAttribute("corner", new BufferAttribute(corners, 2));
      geometry.setIndex([0, 1, 2, 0, 2, 3]);
      return geometry;
    };
    this.#sheets = new Mesh(
      quad(),
      new RawShaderMaterial({
        glslVersion: GLSL3,
        side: DoubleSide,
        vertexShader: SHEET_VERTEX,
        fragmentShader: SHEET_FRAGMENT,
        uniforms: {
          layers: { value: layers },
          only: { value: -1 },
          gap: { value: this.#gap },
          grid: { value: new Vector2(grid.columns, grid.rows) },
          margin: { value: new Vector2() }, // Set at each drawing.
          levels: { value: levels.flatMap((l) => [l.start, l.columns, l.rows]).concat(Array(48).fill(0)).slice(0, 48) },
          levelCount: { value: levels.length },
          values: { value: null },
          colours: { value: colours },
          glass: { value: glass },
          limits: { value: this.#limits },
          faintBelow: { value: 0 },
          faint: { value: FAINT },
          selectedLayer: { value: 0 },
          hoveredLayer: { value: -1 },
        },
      }),
    );
    this.#marks = new Mesh(
      quad(),
      new RawShaderMaterial({
        glslVersion: GLSL3,
        transparent: true,
        depthTest: false,
        depthWrite: false,
        // The shader gives colours that are already multiplied by their opacity.
        blending: CustomBlending,
        blendSrc: OneFactor,
        blendDst: OneMinusSrcAlphaFactor,
        vertexShader: MARK_VERTEX,
        fragmentShader: MARK_FRAGMENT,
        uniforms: { view: { value: new Vector2(1, 1) }, cell: { value: 1 } },
      }),
    );
    this.#marks.renderOrder = 1;
    for (const mesh of [this.#sheets, this.#marks]) {
      mesh.frustumCulled = false;
      this.#scene.add(mesh);
    }

    this.controls = new OrbitControls(this.#camera, canvas);
    this.controls.enableDamping = false;
    this.controls.zoomToCursor = true;
    // Never edge on, where nothing would be left to see, and never from behind or below,
    // where a sheet is the mirror image of the flat view.
    [this.controls.minPolarAngle, this.controls.maxPolarAngle] = [0.6, Math.PI / 2];
    [this.controls.minAzimuthAngle, this.controls.maxAzimuthAngle] = [-Math.PI + 0.3, -0.3];
    this.controls.addEventListener("change", () => {
      this.#follow();
      this.redraw();
    });
    this.controls.addEventListener("start", () => {
      this.#land();
      this.#before = this.#pose();
      if (!this.#whole) this.#framed = null;
    });
    this.controls.addEventListener("end", () => (this.#before = null));
    canvas.addEventListener("webglcontextrestored", () => this.redraw());
    this.#apply();
  }

  /** The number of draw calls in the last picture. */
  get drawCalls(): number {
    return this.#renderer.info.render.calls;
  }

  /** Show an array. The key must always stand for the same values. */
  show(key: string, values: Float32Array): void {
    let texture = this.#textures.get(key);
    if (texture) {
      this.#textures.delete(key); // Moves it to the end, which is the newest.
    } else {
      const { data, width, height } = buildPyramid(values, this.#grid, this.#layers);
      texture = new DataArrayTexture(data, width, height, this.#layers);
      texture.format = RedFormat;
      texture.type = FloatType;
      texture.minFilter = texture.magFilter = NearestFilter;
      texture.needsUpdate = true;
    }
    this.#textures.set(key, texture);
    this.#values = values;
    this.#sheets.material.uniforms["values"]!.value = texture;
    for (const [oldest, old] of this.#textures) {
      if (this.#textures.size <= KEPT) break;
      this.#textures.delete(oldest);
      old.dispose();
    }
    this.redraw();
  }

  setLook(look: Look): void {
    this.#look = look;
    this.#apply();
  }

  setMarks(chosen: Place[], selected: Place | null): void {
    this.#chosen = chosen;
    this.#selected = selected;
    this.#apply();
  }

  hover(place: Place | null, layer: number | null = place?.layer ?? null): void {
    const same = this.#hovered?.layer === place?.layer && this.#hovered?.neuron === place?.neuron;
    if (same && this.#hoveredLayer === layer) return;
    this.#hovered = place;
    this.#hoveredLayer = layer;
    this.#apply();
  }

  /** Move the sheets apart, in widths of a sheet. Neurons keep their place on a sheet. */
  spread(widths: number): void {
    this.#gap = Math.max(1, this.#grid.columns * widths);
    this.#sheets.material.uniforms["gap"]!.value = this.#gap;
    this.#framed?.(false);
    this.#apply();
  }

  resize(width: number, height: number, pixelRatio: number): void {
    if (width < 1 || height < 1) return;
    this.#width = width;
    this.#height = height;
    this.#renderer.setPixelRatio(pixelRatio);
    this.#renderer.setSize(width, height, false);
    Object.assign(this.#camera, { left: -width / 2, right: width / 2, top: height / 2, bottom: -height / 2 });
    this.#camera.updateProjectionMatrix();
    this.#framed?.(false);
    this.redraw();
  }

  /** The whole model, seen from the side where the text goes in and a little above. */
  overview(fly = true): void {
    const { polar, azimuth } = this.#bestView();
    this.#go(this.#wholeFrom(polar, azimuth), fly);
    this.#framed = (again) => this.overview(again);
    this.#whole = true;
  }

  /** The whole stack in the middle of the free space, seen from this direction. */
  #wholeFrom(polar: number, azimuth: number): Pose {
    const { zoom, up } = this.#fit(polar, azimuth, this.#gap);
    this.controls.minZoom = zoom / 4;
    this.controls.maxZoom = Math.max(80, zoom * 4);
    // The room at the bottom is larger, so the middle of the stack is above the middle.
    return { target: up.multiplyScalar(-(ROOM.bottom - ROOM.top) / 2 / zoom), polar, azimuth, zoom };
  }

  /** While a person only turns the whole stack, keep all of it on the screen. */
  #follow(): void {
    if (!this.#whole || !this.#before) return;
    const { target, polar, azimuth, zoom } = this.#pose();
    // The controls round the target again each time, so allow for a hundredth of a pixel.
    if (zoom !== this.#before.zoom || target.distanceTo(this.#before.target) * zoom > 0.01) {
      // They moved it or zoomed, so from here on they decide what is on the screen.
      this.#whole = false;
      this.#framed = null;
      return;
    }
    if (polar === this.#before.polar && azimuth === this.#before.azimuth) return;
    const pose = this.#wholeFrom(polar, azimuth);
    this.#before = pose;
    this.#place(pose);
    this.#framed = (again) => this.#go(this.#wholeFrom(polar, azimuth), again);
  }

  /** The largest size at which the whole stack fits, seen from this direction. */
  #fit(polar: number, azimuth: number, gap: number): { zoom: number; up: Vector3 } {
    const { columns, rows } = this.#grid;
    const edge = MARGIN.share * Math.max(columns, rows);
    const half = new Vector3(((this.#layers - 1) * gap) / 2, rows / 2 + edge, columns / 2 + edge);
    const back = new Vector3().setFromSpherical(new Spherical(1, polar, azimuth));
    const right = new Vector3(0, 1, 0).cross(back).normalize();
    const up = back.clone().cross(right);
    const reach = (axis: Vector3) =>
      2 * (Math.abs(axis.x) * half.x + Math.abs(axis.y) * half.y + Math.abs(axis.z) * half.z);
    const [width, height] = [this.#width - 2 * ROOM.side, this.#height - ROOM.top - ROOM.bottom];
    return { zoom: Math.max(0.01, Math.min(width / reach(right), height / reach(up))), up };
  }

  /**
   * The direction from which most of each sheet is seen, for this shape of window. A wide
   * window gets a flat row of sheets, and a square one gets a steeper row of larger sheets.
   * It does not depend on the spread, so the view does not turn while a person changes that.
   */
  #bestView(): { polar: number; azimuth: number } {
    const { columns, rows } = this.#grid;
    const gap = Math.max(1, columns * SPREAD.start);
    let best = { polar: 1.17, azimuth: -0.6 };
    let most = 0;
    for (let polar = 1; polar <= 1.3; polar += 0.02) {
      for (let azimuth = -1; azimuth <= -0.5; azimuth += 0.02) {
        const facing = Math.sin(polar) * Math.sin(-azimuth);
        // How far the next sheet is shifted on the screen, as a share of a sheet.
        const across = (gap * Math.cos(azimuth)) / Math.sin(-azimuth) / columns;
        const down = (gap * Math.cos(polar)) / facing / rows;
        const free = 1 - Math.max(0, 1 - across) * Math.max(0, 1 - down);
        const seen = this.#fit(polar, azimuth, gap).zoom ** 2 * facing * free;
        if (seen > most) [best, most] = [{ polar, azimuth }, seen];
      }
    }
    return best;
  }

  /** One sheet, seen straight on, as the heatmap shows it. */
  faceLayer(layer: number, fly = true): void {
    const zoom = Math.min(this.#width / (this.#grid.columns * 1.15), this.#height / (this.#grid.rows * 1.15));
    this.#go({ target: new Vector3(this.#x(layer), 0, 0), polar: Math.PI / 2, azimuth: -Math.PI / 2, zoom }, fly);
    this.#framed = (again) => this.faceLayer(layer, again);
    this.#whole = false;
  }

  /** Close to one neuron, seen straight on. */
  zoomTo(place: Place, fly = true): void {
    const zoom = Math.max(26, this.#camera.zoom);
    this.#go({ target: this.#centre(place), polar: Math.PI / 2, azimuth: -Math.PI / 2, zoom }, fly);
    this.#framed = null;
    this.#whole = false;
  }

  /** The room around the neurons of a sheet, in cells. */
  get margin(): Vector2 {
    return this.#sheets.material.uniforms["margin"]!.value as Vector2;
  }

  /** Where the corner of a cell is on the canvas, in CSS pixels. */
  project(layer: number, column: number, row: number): { x: number; y: number } {
    const at = this.#point(layer, column, row).project(this.#camera);
    return { x: ((at.x + 1) / 2) * this.#width, y: ((1 - at.y) / 2) * this.#height };
  }

  projectNeuron(place: Place): { x: number; y: number } {
    const { columns } = this.#grid;
    return this.project(place.layer, (place.neuron % columns) + 0.5, Math.floor(place.neuron / columns) + 0.5);
  }

  /** Whether values beyond the range have a light mark at this size. */
  get hasMarks(): boolean {
    const perPixel = this.#cellsPerPixel();
    if (!perPixel) return false;
    const smallest = this.#renderer.getPixelRatio() / Math.max(perPixel.columns, perPixel.rows);
    return smallest >= MARK_FROM;
  }

  /** Whether something with these edges, in CSS pixels, would cover part of a sheet. */
  covers(box: { left: number; top: number; right: number; bottom: number }): boolean {
    const { columns, rows } = this.#grid;
    const only = this.#look.only;
    const boxCorners = [[box.left, box.top], [box.right, box.top], [box.right, box.bottom], [box.left, box.bottom]];
    for (let layer = 0; layer < this.#layers; layer++) {
      if (only !== null && layer !== only) continue;
      const [a, b, c] = [this.project(layer, 0, 0), this.project(layer, columns, 0), this.project(layer, columns, rows)];
      const d = { x: a.x + c.x - b.x, y: a.y + c.y - b.y };
      const sheet = [a, b, c, d].map(({ x, y }) => [x, y]);
      // Two convex shapes are apart if a line along a side of one of them separates them.
      const lines = [[1, 0], [0, 1], [a.y - b.y, b.x - a.x], [b.y - c.y, c.x - b.x]];
      const apart = lines.some(([nx, ny]) => {
        const along = (points: number[][]) => points.map(([x, y]) => x! * nx! + y! * ny!);
        const [one, two] = [along(sheet), along(boxCorners)];
        return Math.max(...one) <= Math.min(...two) || Math.max(...two) <= Math.min(...one);
      });
      if (!apart) return true;
    }
    return false;
  }

  /** The sheet at a point, also where it has no neuron: the one closest to the person. */
  sheetAt(x: number, y: number): number | null {
    const { columns, rows } = this.#grid;
    const only = this.#look.only;
    const front = this.#camera.getWorldDirection(new Vector3()).x > 0;
    for (let i = 0; i < this.#layers; i++) {
      const layer = front ? i : this.#layers - 1 - i;
      if (only !== null && layer !== only) continue;
      const at = this.#cellAt(layer, x, y);
      if (!at) return null;
      const { x: wide, y: high } = this.margin;
      if (at.column >= -wide && at.column <= columns + wide && at.row >= -high && at.row <= rows + high) return layer;
    }
    return null;
  }

  /** The place on a sheet that is behind a point, or null if the sheet is seen edge on. */
  #cellAt(layer: number, x: number, y: number): { column: number; row: number } | null {
    const forward = this.#camera.getWorldDirection(new Vector3());
    if (Math.abs(forward.x) < 1e-3) return null;
    const start = new Vector3((x / this.#width) * 2 - 1, 1 - (y / this.#height) * 2, 0);
    start.unproject(this.#camera);
    const along = (this.#x(layer) - start.x) / forward.x;
    return {
      column: start.z + along * forward.z + this.#grid.columns / 2,
      row: this.#grid.rows / 2 - (start.y + along * forward.y),
    };
  }

  /**
   * The neuron that a person sees at a point: the strongest one on any sheet. Marked
   * neurons are drawn on top, so they come first.
   */
  pick(x: number, y: number): Place | null {
    const { neurons } = this.#grid;
    const { only, limits } = this.#look;
    let nearest: Place | null = null;
    let distance = 7;
    for (const place of this.#chosen) {
      if (only !== null && place.layer !== only) continue;
      const at = this.projectNeuron(place);
      const away = Math.hypot(at.x - x, at.y - y);
      if (away < distance) [nearest, distance] = [place, away];
    }
    if (nearest) return nearest;

    const perPixel = this.#cellsPerPixel();
    if (!perPixel) return null; // The sheets are seen edge on.
    // Where neurons are smaller than a pixel, take the strongest within two pixels.
    const reach = (cells: number) => (cells > 0.5 ? 2 * cells : 0);

    let best: Place | null = null;
    let most = -1;
    for (let layer = 0; layer < this.#layers; layer++) {
      if (only !== null && layer !== only) continue;
      const at = this.#cellAt(layer, x, y);
      if (!at) return null;
      const { column, row } = at;
      const neuron = strongestIn(this.#values, this.#grid, layer, {
        left: Math.floor(column - reach(perPixel.columns)),
        right: Math.floor(column + reach(perPixel.columns)),
        top: Math.floor(row - reach(perPixel.rows)),
        bottom: Math.floor(row + reach(perPixel.rows)),
      });
      if (neuron === null) continue;
      const size = Math.abs(this.#values[layer * neurons + neuron]!) / limits[layer]!;
      if (size > most) [best, most] = [{ layer, neuron }, size];
    }
    return best;
  }

  /** How many cells one pixel covers in each direction of a sheet, or null if it is seen
      edge on. */
  #cellsPerPixel(): { columns: number; rows: number } | null {
    const [a, b, c] = [this.project(0, 0, 0), this.project(0, 1, 0), this.project(0, 0, 1)];
    const area = Math.abs((b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y));
    if (area < 1e-6) return null;
    return {
      columns: (Math.abs(c.y - a.y) + Math.abs(c.x - a.x)) / area,
      rows: (Math.abs(b.y - a.y) + Math.abs(b.x - a.x)) / area,
    };
  }

  /** Draw once, before the next picture that the screen shows. */
  redraw(): void {
    this.#requested ||= requestAnimationFrame(() => {
      this.#requested = 0;
      this.#marks.material.uniforms["cell"]!.value = this.#camera.zoom;
      (this.#marks.material.uniforms["view"]!.value as Vector2).set(this.#width, this.#height);
      this.#camera.updateMatrixWorld();
      const { columns, rows } = this.#cellsPerPixel() ?? { columns: Infinity, rows: Infinity };
      const least = MARGIN.share * Math.max(this.#grid.columns, this.#grid.rows);
      this.margin.set(
        Math.min(this.#grid.columns, Math.max(least, MARGIN.pixels * columns)),
        Math.min(this.#grid.rows, Math.max(least, MARGIN.pixels * rows)),
      );
      this.#renderer.render(this.#scene, this.#camera);
      this.onDraw();
    });
  }

  #apply(): void {
    const { limits, faintBelow, only, selectedLayer } = this.#look;
    const uniforms = this.#sheets.material.uniforms;
    (this.#limits.image.data as Float32Array).set(limits);
    this.#limits.needsUpdate = true;
    uniforms["hoveredLayer"]!.value = this.#hoveredLayer ?? -1;
    uniforms["faintBelow"]!.value = faintBelow;
    uniforms["only"]!.value = only ?? -1;
    uniforms["selectedLayer"]!.value = selectedLayer;
    this.#sheets.geometry.instanceCount = only === null ? this.#layers : 1;

    const marks = [
      ...this.#chosen.map((place) => ({ place, kind: MARK.chosen })),
      ...(this.#hovered ? [{ place: this.#hovered, kind: MARK.hovered }] : []),
      ...(this.#selected ? [{ place: this.#selected, kind: MARK.selected }] : []),
    ].filter(({ place }) => only === null || place.layer === only);
    const size = 4 * Math.max(1, marks.length);
    const data = { mark: new Float32Array(size), fill: new Float32Array(size) };
    for (const [i, { place, kind }] of marks.entries()) {
      data.mark.set([...this.#centre(place).toArray(), kind], 4 * i);
      data.fill.set(this.#ownColour(place), 4 * i);
    }
    const geometry = this.#marks.geometry;
    const fits = geometry.getAttribute("mark")?.array.length === size;
    // A buffer cannot grow, so replace it together with everything that points to it.
    if (!fits) geometry.dispose();
    for (const name of ["mark", "fill"] as const) {
      if (fits) {
        const attribute = geometry.getAttribute(name) as InstancedBufferAttribute;
        attribute.array.set(data[name]);
        attribute.needsUpdate = true;
      } else {
        geometry.setAttribute(name, new InstancedBufferAttribute(data[name], 4));
      }
    }
    geometry.instanceCount = marks.length;
    this.#marks.visible = marks.length > 0;
    this.redraw();
  }

  /** Red, green and blue from 0 to 1, then 1 above the range, -1 below it, or 0. */
  #ownColour({ layer, neuron }: Place): number[] {
    const { signed, limits, faintBelow } = this.#look;
    const scale = { signed, limit: limits[layer]! };
    const saved = this.#values[layer * this.#grid.neurons + neuron]!;
    const value = Number.isFinite(saved) ? saved : 0; // As in the pyramid.
    const share = Math.abs(value) < faintBelow ? FAINT : 1;
    const colour = TABLE[tableIndex(value, scale.limit)]!;
    const seen = colour.map((c, i) => (GLASS[i]! + share * (c - GLASS[i]!)) / 255);
    return [...seen, isBeyond(value, scale) ? Math.sign(value) : 0];
  }

  #x(layer: number): number {
    return (layer - (this.#layers - 1) / 2) * this.#gap;
  }

  #point(layer: number, column: number, row: number): Vector3 {
    return new Vector3(this.#x(layer), this.#grid.rows / 2 - row, column - this.#grid.columns / 2);
  }

  #centre({ layer, neuron }: Place): Vector3 {
    const { columns } = this.#grid;
    return this.#point(layer, (neuron % columns) + 0.5, Math.floor(neuron / columns) + 0.5);
  }

  #pose(): Pose {
    return {
      target: this.controls.target.clone(),
      polar: this.controls.getPolarAngle(),
      azimuth: this.controls.getAzimuthalAngle(),
      zoom: this.#camera.zoom,
    };
  }

  #place({ target, polar, azimuth, zoom }: Pose): void {
    this.controls.target.copy(target);
    this.#camera.position.setFromSpherical(new Spherical(1000, polar, azimuth)).add(target);
    this.#camera.zoom = zoom;
    this.#camera.updateProjectionMatrix();
  }

  #set(pose: Pose): void {
    this.#place(pose);
    this.controls.update();
    this.redraw();
  }

  /** Move the camera, so that a person can follow where it goes. */
  #go(to: Pose, fly: boolean): void {
    this.#land();
    if (!fly || matchMedia("(prefers-reduced-motion: reduce)").matches) {
      this.#set(to);
      return;
    }
    const from = this.#pose();
    // Turn the short way round.
    const turn = ((((to.azimuth - from.azimuth) % (2 * Math.PI)) + 3 * Math.PI) % (2 * Math.PI)) - Math.PI;
    const start = performance.now();
    const step = (now: number) => {
      const t = Math.min(1, Math.max(0, (now - start) / FLIGHT_MS));
      const share = 1 - (1 - t) ** 3;
      const between = (a: number, b: number) => a + share * (b - a);
      this.#set({
        target: from.target.clone().lerp(to.target, share),
        polar: between(from.polar, to.polar),
        azimuth: from.azimuth + share * turn,
        zoom: from.zoom * (to.zoom / from.zoom) ** share,
      });
      this.#flight = t < 1 ? requestAnimationFrame(step) : 0;
    };
    this.#flight = requestAnimationFrame(step);
  }

  /** Stop where the camera is, for example because the person takes over. */
  #land(): void {
    cancelAnimationFrame(this.#flight);
    this.#flight = 0;
  }
}
