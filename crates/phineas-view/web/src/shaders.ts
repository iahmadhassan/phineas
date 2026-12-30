/** GLSL for the 3D view. The colours are written as they are, without tone mapping. */

import { MARK_FROM, TABLE_SIZE } from "./scale.ts";

export const SHEET_VERTEX = /* glsl */ `
precision highp float;
uniform mat4 modelViewMatrix;
uniform mat4 projectionMatrix;
uniform int layers;
uniform int only;
uniform float gap;
uniform vec2 grid;
uniform vec2 margin;
uniform sampler2D limits;
in vec2 corner;
out vec2 cell;
flat out int layer;
/** Where the colours of this sheet end. */
flat out float limit;

void main() {
  layer = only >= 0 ? only : gl_InstanceID;
  limit = texelFetch(limits, ivec2(layer, 0), 0).r;
  cell = mix(-margin, grid + margin, corner);
  vec3 place = vec3(
    (float(layer) - 0.5 * float(layers - 1)) * gap,
    0.5 * grid.y - cell.y,
    cell.x - 0.5 * grid.x
  );
  gl_Position = projectionMatrix * modelViewMatrix * vec4(place, 1.0);
}
`;

/** The light mark on a neuron beyond the range: a dot above zero, a minus sign below. */
const BEYOND_MARK = /* glsl */ `
float beyondMark(vec2 at, float value, float size) {
  vec2 bar = abs(at) - vec2(max(1.5, 0.22 * size), max(0.5, 0.06 * size));
  float away = value > 0.0 ? length(at) - max(1.0, 0.14 * size) : max(bar.x, bar.y);
  return clamp(0.5 - away, 0.0, 1.0);
}
`;

export const SHEET_FRAGMENT = /* glsl */ `
precision highp float;
precision highp int;
precision highp sampler2DArray;
uniform sampler2DArray values;
uniform sampler2D colours;
uniform ivec3 levels[16];
uniform int levelCount;
uniform vec2 grid;
uniform vec2 margin;
uniform vec3 glass;
uniform float faintBelow;
uniform float faint;
uniform int selectedLayer;
uniform int hoveredLayer;
in vec2 cell;
flat in int layer;
flat in float limit;
out vec4 picture;

const int STEPS = ${(TABLE_SIZE - 3) / 2};
const vec3 LINE = vec3(0.62, 0.68, 0.68);
const vec3 POINTED = vec3(0.34, 0.39, 0.42);
const vec3 INK = vec3(0.09, 0.13, 0.16);

${BEYOND_MARK}
/** Of all sheets behind a pixel, the depth test keeps the one that calls this with the
    largest strength. So the picture never mixes the colours of two neurons. */
void paint(vec3 colour, float strength) {
  picture = vec4(colour, 1.0);
  gl_FragDepth = 1.0 / (1.0 + strength);
}

void main() {
  // How many cells this pixel covers in each direction.
  vec2 covers = fwidth(cell);
  vec2 perCell = 1.0 / covers;

  // The edge of the glass, one pixel wide, or two on the selected layer.
  vec2 fromEdge = min(cell + margin, grid + margin - cell) * perCell;
  float width = layer == selectedLayer ? 2.0 : 1.0;
  float edge = clamp(width + 0.5 - min(fromEdge.x, fromEdge.y), 0.0, 1.0);
  if (edge > 0.0) {
    // Weak neurons of other sheets go behind the edges, strong ones in front.
    if (layer == selectedLayer) paint(mix(glass, INK, edge), 0.95 * edge);
    else if (layer == hoveredLayer) paint(mix(glass, POINTED, edge), 0.6 * edge);
    else paint(mix(glass, LINE, edge), 0.35 * edge);
    return;
  }

  // The strongest neuron that this pixel covers. Take the copy of the sheet in which the
  // pixel covers at most two cells in each direction, and look at all of them, which is
  // three when they are not lined up. Every neuron is then in at least one pixel. That
  // pixel can be just outside the grid, and a pixel farther out finds nothing.
  vec2 half_ = 0.5 * covers * step(1.0, covers);
  float widest = max(covers.x, covers.y);
  int k = clamp(int(ceil(log2(max(widest, 1.0) * 0.5))), 0, levelCount - 1);
  ivec3 level = levels[k];
  float size = exp2(float(k));
  ivec2 low = max(ivec2(floor((cell - half_) / size)), ivec2(0));
  ivec2 high = min(ivec2(floor((cell + half_) / size)), level.yz - 1);
  float value = 0.0;
  for (int row = low.y; row <= high.y; row++) {
    for (int column = low.x; column <= high.x; column++) {
      float here = texelFetch(values, ivec3(column, level.x + row, layer), 0).r;
      if (abs(here) > abs(value)) value = here;
    }
  }

  bool beyond = abs(value) > limit;
  int index = beyond
    ? (value > 0.0 ? 2 * STEPS + 2 : 0)
    : 1 + STEPS + int(floor(value / limit * float(STEPS) + 0.5));
  vec3 colour = texelFetch(colours, ivec2(index, 0), 0).rgb;

  // Once neurons are large enough, keep a thin gap between them, and put a light mark on
  // those beyond the range.
  float smallest = min(perCell.x, perCell.y);
  float covered = 1.0;
  if (smallest > 5.0) {
    vec2 inside = fract(cell);
    vec2 toSide = min(inside, 1.0 - inside) * perCell;
    covered = clamp(min(toSide.x, toSide.y) + 0.5, 0.0, 1.0);
    if (beyond && smallest >= ${MARK_FROM.toFixed(1)}) colour = mix(colour, vec3(0.97), beyondMark((inside - 0.5) * perCell, value, smallest));
  }
  float shown = abs(value) < faintBelow ? covered * faint : covered;
  paint(mix(glass, colour, shown), abs(value) / limit * covered);
}
`;

export const MARK_VERTEX = /* glsl */ `
precision highp float;
uniform mat4 modelViewMatrix;
uniform mat4 projectionMatrix;
uniform vec2 view;
uniform float cell;
in vec2 corner;
in vec4 mark;
in vec4 fill;
out vec2 offset;
flat out int kind;
flat out float radius;
flat out vec4 own;

void main() {
  kind = int(mark.w + 0.5);
  // Never smaller than this on the screen, however far away the neuron is.
  radius = kind == 0 ? max(5.5, 0.71 * cell + 2.0) : max(9.0, 0.5 * cell + 5.0);
  own = fill;
  offset = (corner * 2.0 - 1.0) * (radius + 3.0);
  gl_Position = projectionMatrix * modelViewMatrix * vec4(mark.xyz, 1.0);
  gl_Position.xy += offset / view * 2.0 * gl_Position.w;
}
`;

export const MARK_FRAGMENT = /* glsl */ `
precision highp float;
uniform float cell;
in vec2 offset;
flat in int kind;
flat in float radius;
/** The neuron's own colour, and whether it is beyond the range: 1 above, -1 below, else 0. */
flat in vec4 own;
out vec4 picture;

const vec3 CHOSEN = vec3(0.0, 0.47, 0.44);
const vec3 INK = vec3(0.09, 0.13, 0.16);
const vec3 HALO = vec3(1.0);
${BEYOND_MARK}
void main() {
  // The middle has the neuron's own colour, because a stronger neuron on another sheet may
  // cover the neuron itself.
  if (kind != 2) {
    float inside = clamp(max(3.0, 0.3 * cell) + 0.5 - length(offset), 0.0, 1.0);
    if (inside > 0.0) {
      vec3 colour = own.rgb;
      if (own.a != 0.0 && cell >= ${MARK_FROM.toFixed(1)}) colour = mix(colour, vec3(0.97), beyondMark(offset, own.a, cell));
      picture = vec4(colour, 1.0) * inside;
      return;
    }
  }
  float away;
  if (kind == 1) {
    // Four corners of a square.
    vec2 at = abs(offset);
    away = abs(max(at.x, at.y) - radius);
    if (min(at.x, at.y) < radius * 0.45) away = 99.0;
  } else {
    away = abs(length(offset) - radius);
  }
  float line = clamp(1.4 - away, 0.0, 1.0);
  float halo = clamp(2.6 - away, 0.0, 1.0) * 0.85;
  vec3 colour = kind == 0 ? CHOSEN : INK;
  float opacity = line + halo * (1.0 - line);
  if (opacity <= 0.0) discard;
  picture = vec4(mix(HALO * halo, colour, line), opacity);
}
`;
