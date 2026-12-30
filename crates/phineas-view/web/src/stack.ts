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
import { GLASS, TABLE, TABLE_SIZE, isBeyond, tableIndex } from "./scale.ts";
import type { Scale } from "./scale.ts";
import { MARK_FRAGMENT, MARK_VERTEX, SHEET_FRAGMENT, SHEET_VERTEX } from "./shaders.ts";
import { buildPyramid, levelsFor, strongestIn } from "./strongest.ts";

export interface Place {
  layer: number;
  neuron: number;
}

/** Everything about how the neurons look, apart from the camera. */
export interface Look {
  scale: Scale;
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
  readonly #gap: number;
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

  /** Throws if the browser has no WebGL 2, or cannot hold this many neurons. */
  constructor(canvas: HTMLCanvasElement, grid: Grid, layers: number, look: Look) {
    this.canvas = canvas;
    this.#grid = grid;
    this.#layers = layers;
    this.#gap = Math.max(1, grid.columns * 0.3);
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
          limit: { value: 1 },
          faintBelow: { value: 0 },
          faint: { value: FAINT },
          selectedLayer: { value: 0 },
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
    this.controls.addEventListener("change", () => this.redraw());
    this.controls.addEventListener("start", () => {
      this.#land();
      this.#framed = null;
    });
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

  hover(place: Place | null): void {
    if (this.#hovered?.layer === place?.layer && this.#hovered?.neuron === place?.neuron) return;
    this.#hovered = place;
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

  /** The whole model, seen from the front and a little above. */
  overview(fly = true): void {
    const pose = { target: new Vector3(), polar: 1.17, azimuth: -0.6, zoom: 1 };
    const half = new Vector3(
      ((this.#layers - 1) * this.#gap) / 2,
      this.#grid.rows / 2,
      this.#grid.columns / 2,
    );
    // The size of the whole stack on the screen at one pixel for each cell.
    const back = new Vector3().setFromSpherical(new Spherical(1, pose.polar, pose.azimuth));
    const right = new Vector3(0, 1, 0).cross(back).normalize();
    const up = back.clone().cross(right);
    const reach = (axis: Vector3) =>
      2 * (Math.abs(axis.x) * half.x + Math.abs(axis.y) * half.y + Math.abs(axis.z) * half.z);
    pose.zoom = Math.min(this.#width / (reach(right) * 1.08), this.#height / (reach(up) * 1.14));
    this.controls.minZoom = pose.zoom / 4;
    this.controls.maxZoom = Math.max(80, pose.zoom * 4);
    this.#go(pose, fly);
    this.#framed = (again) => this.overview(again);
  }

  /** One sheet, seen straight on, as the heatmap shows it. */
  faceLayer(layer: number, fly = true): void {
    const zoom = Math.min(this.#width / (this.#grid.columns * 1.15), this.#height / (this.#grid.rows * 1.15));
    this.#go({ target: new Vector3(this.#x(layer), 0, 0), polar: Math.PI / 2, azimuth: -Math.PI / 2, zoom }, fly);
    this.#framed = (again) => this.faceLayer(layer, again);
  }

  /** Close to one neuron, seen straight on. */
  zoomTo(place: Place, fly = true): void {
    const zoom = Math.max(26, this.#camera.zoom);
    this.#go({ target: this.#centre(place), polar: Math.PI / 2, azimuth: -Math.PI / 2, zoom }, fly);
    this.#framed = null;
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

  /**
   * The neuron that a person sees at a point: the strongest one on any sheet. Marked
   * neurons are drawn on top, so they come first.
   */
  pick(x: number, y: number): Place | null {
    const { columns, rows, neurons } = this.#grid;
    const only = this.#look.only;
    let nearest: Place | null = null;
    let distance = 7;
    for (const place of this.#chosen) {
      if (only !== null && place.layer !== only) continue;
      const at = this.projectNeuron(place);
      const away = Math.hypot(at.x - x, at.y - y);
      if (away < distance) [nearest, distance] = [place, away];
    }
    if (nearest) return nearest;

    const forward = this.#camera.getWorldDirection(new Vector3());
    const perPixel = this.#cellsPerPixel();
    if (Math.abs(forward.x) < 1e-3 || !perPixel) return null; // The sheets are seen edge on.
    const start = new Vector3((x / this.#width) * 2 - 1, 1 - (y / this.#height) * 2, 0);
    start.unproject(this.#camera);
    // Where neurons are smaller than a pixel, take the strongest within two pixels.
    const reach = (cells: number) => (cells > 0.5 ? 2 * cells : 0);

    let best: Place | null = null;
    let most = -1;
    for (let layer = 0; layer < this.#layers; layer++) {
      if (only !== null && layer !== only) continue;
      const along = (this.#x(layer) - start.x) / forward.x;
      const column = start.z + along * forward.z + columns / 2;
      const row = rows / 2 - (start.y + along * forward.y);
      const neuron = strongestIn(this.#values, this.#grid, layer, {
        left: Math.floor(column - reach(perPixel.columns)),
        right: Math.floor(column + reach(perPixel.columns)),
        top: Math.floor(row - reach(perPixel.rows)),
        bottom: Math.floor(row + reach(perPixel.rows)),
      });
      if (neuron === null) continue;
      const size = Math.abs(this.#values[layer * neurons + neuron]!);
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
    const { scale, faintBelow, only, selectedLayer } = this.#look;
    const uniforms = this.#sheets.material.uniforms;
    uniforms["limit"]!.value = scale.limit;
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
    const { scale, faintBelow } = this.#look;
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

  #set({ target, polar, azimuth, zoom }: Pose): void {
    this.controls.target.copy(target);
    this.#camera.position.setFromSpherical(new Spherical(1000, polar, azimuth)).add(target);
    this.#camera.zoom = zoom;
    this.#camera.updateProjectionMatrix();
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
