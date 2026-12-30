//! GPU-first WebGL2 Instanced SDF Graph Renderer + Crisp 2D Label/Hull Overlay.
//!
//! Architecture:
//! - Instanced SDF nodes: single quad draw call for ALL nodes (circle, rounded rect, diamond, hexagon).
//! - Instanced edges: single quad draw call for ALL edges (straight/curved, solid/dashed/dotted, arrowheads).
//! - Partial state updates via `gl.bufferSubData` on hover/select/filter (ZERO VBO rebuilds!).
//! - 320 ms GPU cubic ease-out layout morphing via `u_morph` uniform interpolating `a_prevPos -> a_pos`.
//! - Separate transparent Canvas2D overlay for cluster hulls, cached-width labels, and collision culling.

import {
  EF_BRIDGE,
  EF_CONFLICT,
  EF_DIRECTED,
  EF_REFUTED,
  EF_XREF_BRIDGE,
  NF_ARTICULATION,
  NF_CONFLICT,
} from "./binary_codec.js";

const NODE_VS = `#version 300 es
precision highp float;
layout(location = 0) in vec2 a_corner;
layout(location = 1) in vec2 a_pos;
layout(location = 2) in vec2 a_prevPos;
layout(location = 3) in float a_radius;
layout(location = 4) in float a_shape;
layout(location = 5) in vec4 a_color;
layout(location = 6) in float a_state; // bit 0: hidden, bit 1: dimmed, bit 2: hovered, bit 3: selected, bit 4: halo

uniform vec2 u_resolution;
uniform vec2 u_pan;
uniform float u_zoom;
uniform float u_morph;

out vec2 v_local;
out float v_radiusPx;
out float v_shape;
out vec4 v_color;
out float v_state;

void main() {
  int st = int(a_state + 0.5);
  if ((st & 1) != 0) {
    gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
    return;
  }
  vec2 worldPos = mix(a_prevPos, a_pos, u_morph);
  vec2 screenPos = (worldPos * u_zoom) + u_pan + u_resolution * 0.5;
  float rPx = max(2.5, a_radius * pow(u_zoom, 0.55));
  if ((st & 8) != 0 || (st & 4) != 0) rPx *= 1.15;
  float quadHalf = rPx + 6.0;
  vec2 p = screenPos + a_corner * quadHalf;
  vec2 ndc = (p / u_resolution) * 2.0 - 1.0;
  gl_Position = vec4(ndc.x, -ndc.y, 0.0, 1.0);
  v_local = a_corner * quadHalf;
  v_radiusPx = rPx;
  v_shape = a_shape;
  v_color = a_color;
  v_state = a_state;
}`;

const NODE_FS = `#version 300 es
precision highp float;
in vec2 v_local;
in float v_radiusPx;
in float v_shape;
in vec4 v_color;
in float v_state;

uniform vec3 u_bg;
uniform vec3 u_accent;
uniform vec3 u_danger;
uniform float u_dark;

out vec4 outColor;

float sdCircle(vec2 p, float r) { return length(p) - r; }
float sdBox(vec2 p, vec2 b, float r) {
  vec2 q = abs(p) - b + r;
  return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}
float sdDiamond(vec2 p, float r) {
  p = abs(p);
  return (p.x + p.y - r) * 0.70710678;
}
float sdHex(vec2 p, float r) {
  const vec3 k = vec3(-0.866025404, 0.5, 0.577350269);
  p = abs(p);
  p -= 2.0 * min(dot(k.xy, p), 0.0) * k.xy;
  p -= vec2(clamp(p.x, -k.z * r, k.z * r), r);
  return length(p) * sign(p.y);
}

void main() {
  int st = int(v_state + 0.5);
  bool dimmed = (st & 2) != 0;
  bool hovered = (st & 4) != 0;
  bool selected = (st & 8) != 0;
  bool halo = (st & 16) != 0;

  float d;
  int sh = int(v_shape + 0.5);
  if (sh == 1) {
    d = sdBox(v_local, vec2(v_radiusPx * 0.92, v_radiusPx * 0.78), v_radiusPx * 0.24);
  } else if (sh == 2) {
    d = sdDiamond(v_local, v_radiusPx * 1.12);
  } else if (sh == 3) {
    d = sdHex(v_local, v_radiusPx * 0.88);
  } else {
    d = sdCircle(v_local, v_radiusPx);
  }

  float aa = max(0.85, fwidth(d));
  vec4 fillCol = v_color;
  float alphaMul = dimmed ? 0.16 : 1.0;

  // Outer selection / hover / conflict halo
  vec4 col = vec4(0.0);
  if (selected || hovered || halo) {
    float haloWidth = selected ? 3.8 : (hovered ? 2.8 : 2.5);
    float hAlpha = 1.0 - smoothstep(haloWidth - aa, haloWidth + aa, d);
    vec3 hRgb = selected ? u_accent : (halo ? u_danger : (u_dark > 0.5 ? mix(v_color.rgb, vec3(1.0), 0.35) : mix(v_color.rgb, vec3(0.0), 0.25)));
    float hStrength = selected ? 0.42 : (hovered ? 0.34 : 0.30);
    col = vec4(hRgb, hAlpha * hStrength * alphaMul);
  }

  // Border ring
  float borderW = selected ? 2.0 : (hovered ? 1.6 : 1.1);
  vec3 borderRgb = selected ? u_accent : (halo ? u_danger : mix(v_color.rgb, u_bg, u_dark > 0.5 ? 0.38 : 0.42));
  float outerMask = 1.0 - smoothstep(-aa * 0.5, aa * 0.8, d);
  float innerMask = 1.0 - smoothstep(-borderW - aa * 0.5, -borderW + aa * 0.6, d);

  vec3 bodyRgb = mix(borderRgb, fillCol.rgb, innerMask);
  float bodyA = outerMask * fillCol.a * alphaMul;

  // Straight-alpha over-composite body over halo to prevent dark fringes on light themes
  float outA = bodyA + col.a * (1.0 - bodyA);
  if (outA < 0.01) discard;
  vec3 outRgb = (bodyRgb * bodyA + col.rgb * col.a * (1.0 - bodyA)) / outA;
  outColor = vec4(outRgb, outA);
}`;

const EDGE_VS = `#version 300 es
precision highp float;
layout(location = 0) in vec2 a_corner; // x: 0..1 along edge, y: -1..1 across
layout(location = 1) in vec2 a_src;
layout(location = 2) in vec2 a_dst;
layout(location = 3) in vec2 a_prevSrc;
layout(location = 4) in vec2 a_prevDst;
layout(location = 5) in vec4 a_color;
layout(location = 6) in float a_width;
layout(location = 7) in float a_style; // 0 solid, 1 dashed, 2 dotted, bit 4 (+8): directed
layout(location = 8) in float a_state; // bit 0 hidden, bit 1 dimmed, bit 2 highlight

uniform vec2 u_resolution;
uniform vec2 u_pan;
uniform float u_zoom;
uniform float u_morph;

out float v_u;
out float v_v;
out float v_len;
out float v_halfW;
out vec4 v_color;
out float v_style;
out float v_state;

void main() {
  int st = int(a_state + 0.5);
  if ((st & 1) != 0) {
    gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
    return;
  }
  vec2 wSrc = mix(a_prevSrc, a_src, u_morph);
  vec2 wDst = mix(a_prevDst, a_dst, u_morph);
  vec2 sSrc = (wSrc * u_zoom) + u_pan + u_resolution * 0.5;
  vec2 sDst = (wDst * u_zoom) + u_pan + u_resolution * 0.5;
  vec2 dir = sDst - sSrc;
  float len = length(dir);
  if (len < 1.0) {
    gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
    return;
  }
  vec2 tang = dir / len;
  vec2 norm = vec2(-tang.y, tang.x);

  float hw = max(0.65, a_width * (0.48 + 0.16 * min(u_zoom, 1.8)));
  if ((st & 4) != 0) hw *= 1.35;
  float pad = max(hw + 3.0, 6.0);
  vec2 p = mix(sSrc, sDst, a_corner.x) + norm * (a_corner.y * pad);
  vec2 ndc = (p / u_resolution) * 2.0 - 1.0;
  gl_Position = vec4(ndc.x, -ndc.y, 0.0, 1.0);
  v_u = a_corner.x * len;
  v_v = a_corner.y * pad;
  v_len = len;
  v_halfW = hw;
  v_color = a_color;
  v_style = a_style;
  v_state = a_state;
}`;

const EDGE_FS = `#version 300 es
precision highp float;
in float v_u;
in float v_v;
in float v_len;
in float v_halfW;
in vec4 v_color;
in float v_style;
in float v_state;

out vec4 outColor;

void main() {
  int st = int(v_state + 0.5);
  bool dimmed = (st & 2) != 0;
  bool highlight = (st & 4) != 0;
  int rawStyle = int(v_style + 0.5);
  int dashKind = rawStyle & 3;
  bool directed = (rawStyle & 8) != 0;

  float aa = max(0.65, fwidth(v_v));
  float alpha = 1.0 - smoothstep(v_halfW - aa * 0.5, v_halfW + aa * 0.7, abs(v_v));

  // Dash/dot pattern
  if (dashKind == 1) {
    float p = mod(v_u, 12.0);
    if (p > 7.0) alpha *= 0.0;
  } else if (dashKind == 2) {
    float p = mod(v_u, 6.0);
    if (p > 2.2) alpha *= 0.0;
  }

  // Subtle arrowhead near destination (leaves room for node radius)
  if (directed && v_len > 36.0 && !dimmed) {
    float tip = v_len - 13.0;
    float back = tip - 9.0;
    if (v_u >= back && v_u <= tip) {
      float t = 1.0 - (v_u - back) / (tip - back);
      float arrowHalf = max(v_halfW, 4.4 * t);
      float arrowAlpha = 1.0 - smoothstep(arrowHalf - aa * 0.5, arrowHalf + aa * 0.5, abs(v_v));
      alpha = max(alpha, arrowAlpha);
    }
  }

  float mul = highlight ? 0.96 : (dimmed ? 0.08 : 0.62);
  float finalA = alpha * v_color.a * mul;
  if (finalA < 0.01) discard;
  outColor = vec4(v_color.rgb, finalA);
}`;

function compileShader(gl, type, src) {
  const sh = gl.createShader(type);
  gl.shaderSource(sh, src);
  gl.compileShader(sh);
  if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(sh) || "shader compile error";
    gl.deleteShader(sh);
    throw new Error(log);
  }
  return sh;
}

function createProgram(gl, vsSrc, fsSrc) {
  const prog = gl.createProgram();
  const vs = compileShader(gl, gl.VERTEX_SHADER, vsSrc);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fsSrc);
  gl.attachShader(prog, vs);
  gl.attachShader(prog, fs);
  gl.linkProgram(prog);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    const log = gl.getProgramInfoLog(prog) || "program link error";
    gl.deleteProgram(prog);
    throw new Error(log);
  }
  return prog;
}

export function hexToRgb(hex) {
  const h = String(hex || "#64748b").replace("#", "");
  if (h.length !== 6) return [0.39, 0.45, 0.55];
  return [
    parseInt(h.slice(0, 2), 16) / 255,
    parseInt(h.slice(2, 4), 16) / 255,
    parseInt(h.slice(4, 6), 16) / 255,
  ];
}

export class WebGL2Renderer {
  constructor(glCanvas, overlayCanvas) {
    this.kind = "webgl2";
    this.glCanvas = glCanvas;
    this.overlayCanvas = overlayCanvas;
    this.gl = glCanvas.getContext("webgl2", {
      antialias: true,
      alpha: true,
      depth: false,
      stencil: false,
      premultipliedAlpha: false,
      powerPreference: "high-performance",
    });
    if (!this.gl) {
      throw new Error("WebGL2 context unavailable");
    }
    this.ctx2d = overlayCanvas.getContext("2d");
    this.nodeProg = createProgram(this.gl, NODE_VS, NODE_FS);
    this.edgeProg = createProgram(this.gl, EDGE_VS, EDGE_FS);

    this.nodeU = this._uniforms(this.nodeProg, ["u_resolution", "u_pan", "u_zoom", "u_morph", "u_bg", "u_accent", "u_danger", "u_dark"]);
    this.edgeU = this._uniforms(this.edgeProg, ["u_resolution", "u_pan", "u_zoom", "u_morph"]);

    const gl = this.gl;
    // Shared unit quad (-1..1 for nodes, 0..1 x -1..1 for edges)
    this.nodeVao = gl.createVertexArray();
    this.edgeVao = gl.createVertexArray();
    this.nodeQuadBuf = gl.createBuffer();
    this.edgeQuadBuf = gl.createBuffer();

    gl.bindVertexArray(this.nodeVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.nodeQuadBuf);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);

    gl.bindVertexArray(this.edgeVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.edgeQuadBuf);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([0, -1, 1, -1, 0, 1, 1, 1]), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);

    // Instance buffers
    this.nPosBuf = gl.createBuffer();
    this.nPrevBuf = gl.createBuffer();
    this.nRadBuf = gl.createBuffer();
    this.nShapeBuf = gl.createBuffer();
    this.nColorBuf = gl.createBuffer();
    this.nStateBuf = gl.createBuffer();

    this.eSrcBuf = gl.createBuffer();
    this.eDstBuf = gl.createBuffer();
    this.ePrevSrcBuf = gl.createBuffer();
    this.ePrevDstBuf = gl.createBuffer();
    this.eColorBuf = gl.createBuffer();
    this.eWidthBuf = gl.createBuffer();
    this.eStyleBuf = gl.createBuffer();
    this.eStateBuf = gl.createBuffer();

    this._bindInstance(this.nodeVao, 1, this.nPosBuf, 2);
    this._bindInstance(this.nodeVao, 2, this.nPrevBuf, 2);
    this._bindInstance(this.nodeVao, 3, this.nRadBuf, 1);
    this._bindInstance(this.nodeVao, 4, this.nShapeBuf, 1);
    this._bindInstance(this.nodeVao, 5, this.nColorBuf, 4);
    this._bindInstance(this.nodeVao, 6, this.nStateBuf, 1);

    this._bindInstance(this.edgeVao, 1, this.eSrcBuf, 2);
    this._bindInstance(this.edgeVao, 2, this.eDstBuf, 2);
    this._bindInstance(this.edgeVao, 3, this.ePrevSrcBuf, 2);
    this._bindInstance(this.edgeVao, 4, this.ePrevDstBuf, 2);
    this._bindInstance(this.edgeVao, 5, this.eColorBuf, 4);
    this._bindInstance(this.edgeVao, 6, this.eWidthBuf, 1);
    this._bindInstance(this.edgeVao, 7, this.eStyleBuf, 1);
    this._bindInstance(this.edgeVao, 8, this.eStateBuf, 1);

    gl.bindVertexArray(null);
    this.nodeCount = 0;
    this.edgeCount = 0;
    this.widthCache = new Map();
    this.data = null;
    this.nodeRadii = new Float32Array(0);
    this.nodeState = new Float32Array(0);
    this.edgeState = new Float32Array(0);
    this.prevPos = new Float32Array(0);
    this.currPos = new Float32Array(0);
  }

  _uniforms(prog, names) {
    const out = {};
    for (const n of names) out[n] = this.gl.getUniformLocation(prog, n);
    return out;
  }

  _bindInstance(vao, loc, buf, size) {
    const gl = this.gl;
    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, buf);
    gl.enableVertexAttribArray(loc);
    gl.vertexAttribPointer(loc, size, gl.FLOAT, false, 0, 0);
    gl.vertexAttribDivisor(loc, 1);
  }

  resize(width, height, dpr) {
    const pw = Math.max(1, Math.round(width * dpr));
    const ph = Math.max(1, Math.round(height * dpr));
    if (this.glCanvas.width !== pw || this.glCanvas.height !== ph) {
      this.glCanvas.width = pw;
      this.glCanvas.height = ph;
    }
    if (this.overlayCanvas.width !== pw || this.overlayCanvas.height !== ph) {
      this.overlayCanvas.width = pw;
      this.overlayCanvas.height = ph;
    }
    this.width = width;
    this.height = height;
    this.dpr = dpr;
    this.gl.viewport(0, 0, pw, ph);
  }

  uploadData(data, { radii, colors, shapes, edgeColors, edgeWidths, edgeStyles, prevPositions = null }) {
    const gl = this.gl;
    this.data = data;
    this.nodeCount = data.nodeCount;
    this.edgeCount = data.edgeCount;
    this.nodeRadii = radii;
    this.widthCache.clear();

    const pos = new Float32Array(this.nodeCount * 2);
    for (let i = 0; i < this.nodeCount; i += 1) {
      pos[i * 2] = data.nodes.x[i];
      pos[i * 2 + 1] = data.nodes.y[i];
    }
    const prev =
      prevPositions && prevPositions.length === pos.length ? prevPositions : pos;
    this.currPos = pos;
    this.prevPos = prev;

    const eSrc = new Float32Array(this.edgeCount * 2);
    const eDst = new Float32Array(this.edgeCount * 2);
    const epSrc = new Float32Array(this.edgeCount * 2);
    const epDst = new Float32Array(this.edgeCount * 2);
    for (let i = 0; i < this.edgeCount; i += 1) {
      const s = data.edges.src[i];
      const d = data.edges.dst[i];
      eSrc[i * 2] = pos[s * 2]; eSrc[i * 2 + 1] = pos[s * 2 + 1];
      eDst[i * 2] = pos[d * 2]; eDst[i * 2 + 1] = pos[d * 2 + 1];
      epSrc[i * 2] = prev[s * 2]; epSrc[i * 2 + 1] = prev[s * 2 + 1];
      epDst[i * 2] = prev[d * 2]; epDst[i * 2 + 1] = prev[d * 2 + 1];
    }

    this.nodeState = new Float32Array(this.nodeCount);
    this.edgeState = new Float32Array(this.edgeCount);

    gl.bindBuffer(gl.ARRAY_BUFFER, this.nPosBuf); gl.bufferData(gl.ARRAY_BUFFER, pos, gl.DYNAMIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.nPrevBuf); gl.bufferData(gl.ARRAY_BUFFER, prev, gl.DYNAMIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.nRadBuf); gl.bufferData(gl.ARRAY_BUFFER, radii, gl.DYNAMIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.nShapeBuf); gl.bufferData(gl.ARRAY_BUFFER, shapes, gl.DYNAMIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.nColorBuf); gl.bufferData(gl.ARRAY_BUFFER, colors, gl.DYNAMIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.nStateBuf); gl.bufferData(gl.ARRAY_BUFFER, this.nodeState, gl.DYNAMIC_DRAW);

    gl.bindBuffer(gl.ARRAY_BUFFER, this.eSrcBuf); gl.bufferData(gl.ARRAY_BUFFER, eSrc, gl.DYNAMIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.eDstBuf); gl.bufferData(gl.ARRAY_BUFFER, eDst, gl.DYNAMIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.ePrevSrcBuf); gl.bufferData(gl.ARRAY_BUFFER, epSrc, gl.DYNAMIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.ePrevDstBuf); gl.bufferData(gl.ARRAY_BUFFER, epDst, gl.DYNAMIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.eColorBuf); gl.bufferData(gl.ARRAY_BUFFER, edgeColors, gl.DYNAMIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.eWidthBuf); gl.bufferData(gl.ARRAY_BUFFER, edgeWidths, gl.DYNAMIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.eStyleBuf); gl.bufferData(gl.ARRAY_BUFFER, edgeStyles, gl.DYNAMIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.eStateBuf); gl.bufferData(gl.ARRAY_BUFFER, this.edgeState, gl.DYNAMIC_DRAW);
  }

  /**
   * Update ONLY the per-node colors via `bufferSubData` (no VBO reallocation!).
   */
  updateColors(colors) {
    if (!this.nodeCount) return;
    const gl = this.gl;
    gl.bindBuffer(gl.ARRAY_BUFFER, this.nColorBuf);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, colors);
  }

  /**
   * Update ONLY the per-node / per-edge state bitmasks via `bufferSubData` (zero VBO rebuild!).
   */
  updateStates(nodeState, edgeState) {
    const gl = this.gl;
    if (this.nodeCount && nodeState) {
      gl.bindBuffer(gl.ARRAY_BUFFER, this.nStateBuf);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, nodeState);
    }
    if (this.edgeCount && edgeState) {
      gl.bindBuffer(gl.ARRAY_BUFFER, this.eStateBuf);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, edgeState);
    }
  }

  render({ panX, panY, zoom, morph, theme, hoveredIdx, selectedIdx, nodeState, labelThreshold = 0.68, showLabels = true }) {
    const gl = this.gl;
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);

    const w = this.width || 1;
    const h = this.height || 1;

    if (this.edgeCount > 0) {
      gl.useProgram(this.edgeProg);
      gl.uniform2f(this.edgeU.u_resolution, w, h);
      gl.uniform2f(this.edgeU.u_pan, panX, panY);
      gl.uniform1f(this.edgeU.u_zoom, zoom);
      gl.uniform1f(this.edgeU.u_morph, morph);
      gl.bindVertexArray(this.edgeVao);
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, this.edgeCount);
    }

    if (this.nodeCount > 0) {
      gl.useProgram(this.nodeProg);
      gl.uniform2f(this.nodeU.u_resolution, w, h);
      gl.uniform2f(this.nodeU.u_pan, panX, panY);
      gl.uniform1f(this.nodeU.u_zoom, zoom);
      gl.uniform1f(this.nodeU.u_morph, morph);
      gl.uniform3fv(this.nodeU.u_bg, theme.bgRgb);
      gl.uniform3fv(this.nodeU.u_accent, theme.accentRgb);
      gl.uniform3fv(this.nodeU.u_danger, theme.dangerRgb);
      gl.uniform1f(this.nodeU.u_dark, theme.isDark ? 1.0 : 0.0);
      gl.bindVertexArray(this.nodeVao);
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, this.nodeCount);
    }
    gl.bindVertexArray(null);

    this._renderOverlay({ panX, panY, zoom, morph, theme, hoveredIdx, selectedIdx, nodeState, labelThreshold, showLabels });
  }

  _renderOverlay({ panX, panY, zoom, morph, theme, hoveredIdx, selectedIdx, nodeState, labelThreshold, showLabels }) {
    const ctx = this.ctx2d;
    if (!ctx || !this.data) return;
    const dpr = this.dpr || 1;
    const w = this.width || 1;
    const h = this.height || 1;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);

    // 1. Cluster bounding boxes (Combined Universe mode)
    const clusters = this.data.clusters || [];
    if (clusters.length > 0) {
      ctx.save();
      ctx.font = "600 12px Inter, system-ui, -apple-system, sans-serif";
      for (const c of clusters) {
        const sx0 = c.minX * zoom + panX + w * 0.5;
        const sy0 = c.minY * zoom + panY + h * 0.5;
        const sx1 = c.maxX * zoom + panX + w * 0.5;
        const sy1 = c.maxY * zoom + panY + h * 0.5;
        const cw = sx1 - sx0;
        const ch = sy1 - sy0;
        if (sx1 < -20 || sx0 > w + 20 || sy1 < -20 || sy0 > h + 20) continue;
        ctx.fillStyle = theme.isDark ? "rgba(56, 189, 248, 0.04)" : "rgba(2, 132, 199, 0.045)";
        ctx.strokeStyle = theme.isDark ? "rgba(148, 163, 184, 0.25)" : "rgba(71, 85, 105, 0.22)";
        ctx.lineWidth = 1;
        ctx.setLineDash([6, 4]);
        ctx.beginPath();
        if (ctx.roundRect) ctx.roundRect(sx0, sy0, cw, ch, 12);
        else ctx.rect(sx0, sy0, cw, ch);
        ctx.fill();
        ctx.stroke();
        ctx.setLineDash([]);
        ctx.fillStyle = theme.labelMuted;
        ctx.fillText(c.label, sx0 + 10, sy0 + 16);
      }
      ctx.restore();
    }

    if (!showLabels) return;

    // 2. Collision-culled node labels with cached `measureText` widths
    const n = this.nodeCount;
    const labels = this.data.nodes.labels;
    const deg = this.data.nodes.degree;
    const pr = this.data.nodes.pagerank;
    const maxPr = this.data.stats.maxPr || 1;
    const alwaysShowAll = n <= 90 && zoom >= 0.42;

    const candidates = [];
    for (let i = 0; i < n; i += 1) {
      const st = nodeState ? nodeState[i] | 0 : 0;
      if ((st & 1) !== 0) continue;
      const isFocus = i === selectedIdx || i === hoveredIdx;
      const isDim = (st & 2) !== 0;
      if (isDim && !isFocus) continue;
      const imp = pr[i] / maxPr;
      if (!isFocus && !alwaysShowAll && zoom < labelThreshold && imp < 0.22) continue;
      const wx = this.prevPos[i * 2] + (this.currPos[i * 2] - this.prevPos[i * 2]) * morph;
      const wy = this.prevPos[i * 2 + 1] + (this.currPos[i * 2 + 1] - this.prevPos[i * 2 + 1]) * morph;
      const sx = wx * zoom + panX + w * 0.5;
      const sy = wy * zoom + panY + h * 0.5;
      if (sx < -60 || sx > w + 60 || sy < -30 || sy > h + 30) continue;
      candidates.push({ i, sx, sy, score: isFocus ? 999 : imp + deg[i] * 0.002, isFocus });
    }
    candidates.sort((a, b) => b.score - a.score);

    const fontPx = Math.max(10.5, Math.min(12.5, 11 * Math.pow(zoom, 0.12)));
    ctx.font = `500 ${fontPx.toFixed(1)}px Inter, system-ui, -apple-system, sans-serif`;
    ctx.textAlign = "center";
    ctx.textBaseline = "top";

    const placed = [];
    const maxLabels = Math.min(candidates.length, zoom >= 1.2 ? 260 : 120);
    for (let k = 0; k < maxLabels; k += 1) {
      const c = candidates[k];
      const raw = labels[c.i] || this.data.nodes.ids[c.i];
      const text = raw.length > 26 && !c.isFocus ? `${raw.slice(0, 24)}…` : raw;
      let tw = this.widthCache.get(text);
      if (tw === undefined) {
        tw = ctx.measureText(text).width;
        if (this.widthCache.size < 4096) this.widthCache.set(text, tw);
      }
      const rPx = Math.max(2.5, this.nodeRadii[c.i] * Math.pow(zoom, 0.55));
      const lx = c.sx;
      const ly = c.sy + rPx + 4;
      const x0 = lx - tw * 0.5 - 4;
      const x1 = lx + tw * 0.5 + 4;
      const y0 = ly - 1;
      const y1 = ly + fontPx + 2;

      if (!c.isFocus) {
        let hit = false;
        for (let p = 0; p < placed.length; p += 1) {
          const b = placed[p];
          if (x0 < b[2] && x1 > b[0] && y0 < b[3] && y1 > b[1]) {
            hit = true;
            break;
          }
        }
        if (hit) continue;
      }
      placed.push([x0, y0, x1, y1]);

      // Pill backdrop for AA readability over dense edges
      ctx.fillStyle = c.isFocus ? theme.labelBgFocus : theme.labelBg;
      ctx.beginPath();
      if (ctx.roundRect) ctx.roundRect(x0, y0, x1 - x0, y1 - y0, 4);
      else ctx.rect(x0, y0, x1 - x0, y1 - y0);
      ctx.fill();

      ctx.fillStyle = c.isFocus ? theme.labelFocus : theme.label;
      ctx.fillText(text, lx, ly + 0.5);
    }
  }

  dispose() {
    const gl = this.gl;
    if (!gl) return;
    gl.deleteProgram(this.nodeProg);
    gl.deleteProgram(this.edgeProg);
    gl.deleteVertexArray(this.nodeVao);
    gl.deleteVertexArray(this.edgeVao);
    for (const buf of [
      this.nodeQuadBuf, this.edgeQuadBuf,
      this.nPosBuf, this.nPrevBuf, this.nRadBuf, this.nShapeBuf, this.nColorBuf, this.nStateBuf,
      this.eSrcBuf, this.eDstBuf, this.ePrevSrcBuf, this.ePrevDstBuf, this.eColorBuf,
      this.eWidthBuf, this.eStyleBuf, this.eStateBuf,
    ]) {
      gl.deleteBuffer(buf);
    }
  }
}

export { EF_BRIDGE, EF_CONFLICT, EF_DIRECTED, EF_REFUTED, EF_XREF_BRIDGE, NF_ARTICULATION, NF_CONFLICT };
