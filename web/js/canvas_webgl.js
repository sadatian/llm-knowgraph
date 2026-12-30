//! Zero-dependency WebGL graph renderer for large preset AOT layouts (Tasks 10.1.3 & 4.5.1).
//! Strict CSP compatible (`script-src 'self'`). No external libraries or eval.

const DEFAULT_NODE_COLOR = [0.23, 0.51, 0.96, 1.0]; // #3b82f6
const DEFAULT_EDGE_COLOR = [0.58, 0.64, 0.72, 0.55]; // #94a3b8
const DEFAULT_BG_COLOR = [0.06, 0.09, 0.16, 1.0]; // #0f172a
const DEFAULT_NODE_SIZE = 6.0;
const MAX_OVERLAY_LABELS = 120;
const MAX_EDGE_GRID_CELLS = 64;

const EDGE_VERTEX_SHADER = `
attribute vec2 a_position;
attribute vec4 a_color;
attribute float a_lineDist;
attribute float a_style;
uniform vec2 u_resolution;
uniform vec2 u_pan;
uniform float u_zoom;
varying vec4 v_color;
varying float v_lineDist;
varying float v_style;
void main() {
  vec2 world = a_position * u_zoom + u_pan;
  vec2 clip = (world / u_resolution) * 2.0 - 1.0;
  gl_Position = vec4(clip.x, -clip.y, 0.0, 1.0);
  v_color = a_color;
  v_lineDist = a_lineDist * u_zoom;
  v_style = a_style;
}
`;

const EDGE_FRAGMENT_SHADER = `
precision mediump float;
varying vec4 v_color;
varying float v_lineDist;
varying float v_style;
void main() {
  if (v_style > 0.5 && v_style < 1.5) {
    if (mod(v_lineDist, 13.0) > 8.0) discard;
  } else if (v_style >= 1.5) {
    if (mod(v_lineDist, 7.0) > 2.5) discard;
  }
  gl_FragColor = v_color;
}
`;

const ARROW_VERTEX_SHADER = `
attribute vec2 a_position;
attribute vec4 a_color;
uniform vec2 u_resolution;
uniform vec2 u_pan;
uniform float u_zoom;
varying vec4 v_color;
void main() {
  vec2 world = a_position * u_zoom + u_pan;
  vec2 clip = (world / u_resolution) * 2.0 - 1.0;
  gl_Position = vec4(clip.x, -clip.y, 0.0, 1.0);
  v_color = a_color;
}
`;

const ARROW_FRAGMENT_SHADER = `
precision mediump float;
varying vec4 v_color;
void main() {
  gl_FragColor = v_color;
}
`;

const NODE_VERTEX_SHADER = `
attribute vec2 a_position;
attribute vec4 a_color;
attribute float a_size;
uniform vec2 u_resolution;
uniform vec2 u_pan;
uniform float u_zoom;
uniform float u_dpr;
varying vec4 v_color;
void main() {
  vec2 world = a_position * u_zoom + u_pan;
  vec2 clip = (world / u_resolution) * 2.0 - 1.0;
  gl_Position = vec4(clip.x, -clip.y, 0.0, 1.0);
  gl_PointSize = max(2.0, a_size * u_dpr * clamp(sqrt(u_zoom), 0.6, 2.5));
  v_color = a_color;
}
`;

const NODE_FRAGMENT_SHADER = `
precision mediump float;
varying vec4 v_color;
void main() {
  vec2 d = gl_PointCoord - vec2(0.5);
  float dist = length(d);
  if (dist > 0.5) discard;
  float alpha = smoothstep(0.5, 0.38, dist);
  gl_FragColor = vec4(v_color.rgb, v_color.a * alpha);
}
`;

/**
 * Determine whether the WebGL renderer should be used for a given graph size.
 * @param {number} elementCount Total number of nodes + edges.
 * @param {number} [threshold=2000] Element count threshold above which WebGL is preferred.
 * @returns {boolean}
 */
export function shouldUseWebGL(elementCount, threshold = 2000) {
  return Number(elementCount) >= Number(threshold);
}

/**
 * Parse a CSS hex color (`#rgb`, `#rrggbb`, `#rrggbbaa`) or RGBA array into `[r, g, b, a]` floats in 0..1.
 * @param {string|number[]|undefined|null} color
 * @param {number[]} fallback
 * @returns {number[]}
 */
function parseColor(color, fallback) {
  if (!color) return fallback;
  if (Array.isArray(color) && color.length >= 3) {
    return [
      Number(color[0]) || 0,
      Number(color[1]) || 0,
      Number(color[2]) || 0,
      color.length >= 4 ? Number(color[3]) : 1.0,
    ];
  }
  if (typeof color !== "string") return fallback;
  const s = color.trim();
  if (s.startsWith("#")) {
    const hex = s.slice(1);
    if (hex.length === 3) {
      return [
        parseInt(hex[0] + hex[0], 16) / 255,
        parseInt(hex[1] + hex[1], 16) / 255,
        parseInt(hex[2] + hex[2], 16) / 255,
        1.0,
      ];
    }
    if (hex.length === 6 || hex.length === 8) {
      return [
        parseInt(hex.slice(0, 2), 16) / 255,
        parseInt(hex.slice(2, 4), 16) / 255,
        parseInt(hex.slice(4, 6), 16) / 255,
        hex.length === 8 ? parseInt(hex.slice(6, 8), 16) / 255 : 1.0,
      ];
    }
  }
  return fallback;
}

function encodeEdgeStyle(style) {
  if (style === "dashed") return 1.0;
  if (style === "dotted") return 2.0;
  return 0.0;
}

function compileShader(gl, type, source) {
  const shader = gl.createShader(type);
  if (!shader) return null;
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    gl.deleteShader(shader);
    return null;
  }
  return shader;
}

function createProgram(gl, vsSource, fsSource) {
  const vs = compileShader(gl, gl.VERTEX_SHADER, vsSource);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fsSource);
  if (!vs || !fs) {
    if (vs) gl.deleteShader(vs);
    if (fs) gl.deleteShader(fs);
    return null;
  }
  const program = gl.createProgram();
  if (!program) {
    gl.deleteShader(vs);
    gl.deleteShader(fs);
    return null;
  }
  gl.attachShader(program, vs);
  gl.attachShader(program, fs);
  gl.linkProgram(program);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    gl.deleteProgram(program);
    return null;
  }
  return program;
}

function clamp(val, min, max) {
  return Math.max(min, Math.min(max, val));
}

function truncateLabel(text, maxLen = 30) {
  const s = String(text ?? "");
  if (s.length <= maxLen) return s;
  return `${s.slice(0, maxLen - 1)}…`;
}

function boxesOverlap(a, b) {
  return !(a.x2 < b.x1 || a.x1 > b.x2 || a.y2 < b.y1 || a.y1 > b.y2);
}

function pointToSegmentDistSq(px, py, x1, y1, x2, y2) {
  const vx = x2 - x1;
  const vy = y2 - y1;
  const lenSq = vx * vx + vy * vy;
  let t = lenSq > 1e-9 ? ((px - x1) * vx + (py - y1) * vy) / lenSq : 0;
  t = clamp(t, 0, 1);
  const cx = x1 + t * vx;
  const cy = y1 + t * vy;
  const dx = px - cx;
  const dy = py - cy;
  return dx * dx + dy * dy;
}

function normalizePreviewSets(preview) {
  if (!preview || typeof preview !== "object") return null;
  const added = new Set(Array.isArray(preview.added_ids) ? preview.added_ids : []);
  const updated = new Set(Array.isArray(preview.updated_ids) ? preview.updated_ids : []);
  const conflict = new Set(Array.isArray(preview.conflict_ids) ? preview.conflict_ids : []);
  if (added.size === 0 && updated.size === 0 && conflict.size === 0) return null;
  return { added, updated, conflict };
}

/**
 * Lightweight WebGL graph renderer for preset AOT node/edge coordinates,
 * with a synchronized 2D label/preview overlay, dashed/dotted edges,
 * directed arrowheads, and uniform spatial-grid node/edge picking.
 */
export class WebGLGraphRenderer {
  /**
   * @param {HTMLElement|HTMLCanvasElement} target Container element or existing canvas.
   * @param {object} [options]
   * @param {string|number[]} [options.backgroundColor] Canvas clear color.
   * @param {boolean} [options.enableInteractions=true] Enable mouse drag pan and wheel zoom.
   * @param {number} [options.minZoom=0.05]
   * @param {number} [options.maxZoom=12]
   */
  constructor(target, options = {}) {
    this._options = options;
    this._theme = {
      hoverEdgeColor: "rgba(56, 189, 248, 0.85)",
      hoverRingColor: "rgba(56, 189, 248, 0.9)",
      hoverTextColor: "#38bdf8",
      selectedColor: "#ffffff",
      hubLabelColor: "#e2e8f0",
      labelOutlineColor: "rgba(11, 17, 32, 0.92)",
      labelPillBg: "rgba(11, 17, 32, 0.9)",
      labelPillText: "#f8fafc",
      deltaConflictText: "#fca5a5",
      deltaUpdatedText: "#fcd34d",
      deltaAddedText: "#86efac",
      ...(options.theme || {}),
    };
    this._bgColor = parseColor(options.backgroundColor || this._theme.bgHex, DEFAULT_BG_COLOR);
    this._minZoom = Number.isFinite(options.minZoom) ? options.minZoom : 0.05;
    this._maxZoom = Number.isFinite(options.maxZoom) ? options.maxZoom : 12.0;

    this._panX = 0;
    this._panY = 0;
    this._zoom = 1.0;

    this._nodeCount = 0;
    this._edgeVertexCount = 0;
    this._arrowVertexCount = 0;
    this._bounds = { minX: 0, maxX: 0, minY: 0, maxY: 0, valid: false };

    // Graph records + spatial hash index for fast picking & label overlay
    this._nodes = [];
    this._nodesById = new Map();
    this._hubOrder = [];
    this._edges = [];
    this._edgesById = new Map();
    this._gridCellSize = 128;
    this._nodeGrid = new Map();
    this._edgeGrid = new Map();
    this._globalEdges = [];

    // Interactive/visual state
    this._selectedId = null;
    this._hoveredId = null;
    this._deltaPreview = null;

    this._supported = false;
    this._destroyed = false;
    this._ownsCanvas = false;
    this._mutatedParentPosition = false;
    this._prevParentPosition = "";
    this._parentEl = null;
    this._gl = null;
    this._canvas = null;
    this._labelCanvas = null;
    this._labelCtx = null;

    this._edgeProgram = null;
    this._arrowProgram = null;
    this._nodeProgram = null;
    this._locs = {};
    this._buffers = {};
    this._resizeObserver = null;
    this._lastDpr = 0;
    this._isDragging = false;
    this._lastX = 0;
    this._lastY = 0;
    this._activePointers = new Map();
    this._hadMultiTouch = false;
    this._pointerMaxMove = 0;

    this._onMouseDown = this._handleMouseDown.bind(this);
    this._onMouseMove = this._handleMouseMove.bind(this);
    this._onMouseUp = this._handleMouseUp.bind(this);
    this._onWheel = this._handleWheel.bind(this);
    this._onPointerDown = this._handlePointerDown.bind(this);
    this._onPointerMove = this._handlePointerMove.bind(this);
    this._onPointerUp = this._handlePointerUp.bind(this);
    this._onPointerCancel = this._handlePointerCancel.bind(this);
    this._onWindowResize = this._handleWindowResize.bind(this);

    if (typeof document === "undefined" || !target) {
      return;
    }

    if (target.tagName && target.tagName.toLowerCase() === "canvas") {
      this._canvas = target;
      this._parentEl = target.parentNode || null;
    } else {
      this._parentEl = target;
      this._canvas = document.createElement("canvas");
      this._canvas.style.width = "100%";
      this._canvas.style.height = "100%";
      this._canvas.style.display = "block";
      target.appendChild(this._canvas);
      this._ownsCanvas = true;
    }

    const glAttrs = { antialias: true, alpha: true, preserveDrawingBuffer: false };
    this._gl =
      this._canvas.getContext("webgl2", glAttrs) ||
      this._canvas.getContext("webgl", glAttrs) ||
      this._canvas.getContext("experimental-webgl", glAttrs);

    if (!this._gl) {
      return;
    }

    const gl = this._gl;
    this._edgeProgram = createProgram(gl, EDGE_VERTEX_SHADER, EDGE_FRAGMENT_SHADER);
    this._arrowProgram = createProgram(gl, ARROW_VERTEX_SHADER, ARROW_FRAGMENT_SHADER);
    this._nodeProgram = createProgram(gl, NODE_VERTEX_SHADER, NODE_FRAGMENT_SHADER);
    if (!this._edgeProgram || !this._arrowProgram || !this._nodeProgram) {
      this.destroy();
      return;
    }

    this._locs = {
      edge: {
        u_resolution: gl.getUniformLocation(this._edgeProgram, "u_resolution"),
        u_pan: gl.getUniformLocation(this._edgeProgram, "u_pan"),
        u_zoom: gl.getUniformLocation(this._edgeProgram, "u_zoom"),
        a_position: gl.getAttribLocation(this._edgeProgram, "a_position"),
        a_color: gl.getAttribLocation(this._edgeProgram, "a_color"),
        a_lineDist: gl.getAttribLocation(this._edgeProgram, "a_lineDist"),
        a_style: gl.getAttribLocation(this._edgeProgram, "a_style"),
      },
      arrow: {
        u_resolution: gl.getUniformLocation(this._arrowProgram, "u_resolution"),
        u_pan: gl.getUniformLocation(this._arrowProgram, "u_pan"),
        u_zoom: gl.getUniformLocation(this._arrowProgram, "u_zoom"),
        a_position: gl.getAttribLocation(this._arrowProgram, "a_position"),
        a_color: gl.getAttribLocation(this._arrowProgram, "a_color"),
      },
      node: {
        u_resolution: gl.getUniformLocation(this._nodeProgram, "u_resolution"),
        u_pan: gl.getUniformLocation(this._nodeProgram, "u_pan"),
        u_zoom: gl.getUniformLocation(this._nodeProgram, "u_zoom"),
        u_dpr: gl.getUniformLocation(this._nodeProgram, "u_dpr"),
        a_position: gl.getAttribLocation(this._nodeProgram, "a_position"),
        a_color: gl.getAttribLocation(this._nodeProgram, "a_color"),
        a_size: gl.getAttribLocation(this._nodeProgram, "a_size"),
      },
    };

    this._buffers = {
      edgePos: gl.createBuffer(),
      edgeCol: gl.createBuffer(),
      edgeDist: gl.createBuffer(),
      edgeStyle: gl.createBuffer(),
      arrowPos: gl.createBuffer(),
      arrowCol: gl.createBuffer(),
      nodePos: gl.createBuffer(),
      nodeCol: gl.createBuffer(),
      nodeSize: gl.createBuffer(),
    };

    this._mountLabelOverlay();

    this._supported = true;
    this._syncSize();

    if (typeof ResizeObserver !== "undefined") {
      this._resizeObserver = new ResizeObserver(() => {
        if (!this._destroyed) {
          this.resize();
        }
      });
      this._resizeObserver.observe(this._canvas);
    }
    if (typeof window !== "undefined") {
      window.addEventListener("resize", this._onWindowResize);
    }

    if (options.enableInteractions !== false) {
      this._canvas.style.touchAction = "none";
      this._canvas.addEventListener("pointerdown", this._onPointerDown);
      this._canvas.addEventListener("pointermove", this._onPointerMove);
      this._canvas.addEventListener("pointerup", this._onPointerUp);
      this._canvas.addEventListener("pointercancel", this._onPointerCancel);
      this._canvas.addEventListener("mousedown", this._onMouseDown);
      window.addEventListener("mousemove", this._onMouseMove);
      window.addEventListener("mouseup", this._onMouseUp);
      this._canvas.addEventListener("wheel", this._onWheel, { passive: false });
    }
  }

  _mountLabelOverlay() {
    const parent = this._parentEl;
    if (!parent || typeof document === "undefined") return;
    if (parent.style && typeof getComputedStyle === "function") {
      try {
        if (getComputedStyle(parent).position === "static") {
          this._prevParentPosition = parent.style.position;
          parent.style.position = "relative";
          this._mutatedParentPosition = true;
        }
      } catch {
        // Ignore non-Element parentNode stubs
      }
    }
    const overlay = document.createElement("canvas");
    overlay.className = "webgl-label-overlay";
    overlay.setAttribute("aria-hidden", "true");
    overlay.style.position = "absolute";
    overlay.style.inset = "0";
    overlay.style.width = "100%";
    overlay.style.height = "100%";
    overlay.style.pointerEvents = "none";
    if (this._canvas.nextSibling) {
      parent.insertBefore(overlay, this._canvas.nextSibling);
    } else {
      parent.appendChild(overlay);
    }
    this._labelCanvas = overlay;
    this._labelCtx = overlay.getContext("2d");
  }

  /**
   * Whether WebGL initialized successfully and the renderer is usable.
   * @returns {boolean}
   */
  isSupported() {
    return this._supported && !this._destroyed && this._gl !== null;
  }

  /**
   * Current pan/zoom transform state.
   * @returns {{panX: number, panY: number, zoom: number}}
   */
  getTransform() {
    return { panX: this._panX, panY: this._panY, zoom: this._zoom };
  }

  /**
   * Update the pan/zoom transform matrix directly.
   * @param {number} panX
   * @param {number} panY
   * @param {number} zoom
   */
  setTransform(panX, panY, zoom) {
    this._panX = Number.isFinite(panX) ? panX : this._panX;
    this._panY = Number.isFinite(panY) ? panY : this._panY;
    if (Number.isFinite(zoom)) {
      this._zoom = clamp(zoom, this._minZoom, this._maxZoom);
    }
  }

  /**
   * Highlight a selected node or edge by ID.
   * @param {string|null} id
   */
  setSelectedId(id) {
    const next = id || null;
    if (this._selectedId === next) return;
    this._selectedId = next;
    this.render();
  }

  /**
   * Highlight a hovered node or edge by ID.
   * @param {string|null} id
   */
  setHoveredId(id) {
    const next = id || null;
    if (this._hoveredId === next) return;
    this._hoveredId = next;
    this.render();
  }

  /**
   * Apply Delta Studio preview diff highlights on the 2D overlay without leaving WebGL.
   * @param {{added_ids?: string[], updated_ids?: string[], conflict_ids?: string[]}|null} preview
   */
  setDeltaPreviewDiff(preview) {
    this._deltaPreview = normalizePreviewSets(preview);
    this.render();
  }

  /**
   * Smoothly center the viewport on a node ID and optionally enforce a minimum zoom.
   * @param {string} id
   * @param {number} [minZoom=1.15]
   * @returns {boolean} True when the node was found and centered.
   */
  centerOnNode(id, minZoom = 1.15) {
    if (!this.isSupported() || !id) return false;
    const node = this._nodesById.get(id);
    if (!node) return false;
    this._syncSize();
    const width = this._canvas.clientWidth || 1;
    const height = this._canvas.clientHeight || 1;
    this._zoom = clamp(Math.max(this._zoom, Number.isFinite(minZoom) ? minZoom : 1.15), this._minZoom, this._maxZoom);
    this._panX = width * 0.5 - node.x * this._zoom;
    this._panY = height * 0.5 - node.y * this._zoom;
    this.render();
    return true;
  }

  /**
   * Upload preset AOT graph skeleton data to GPU buffers and build uniform spatial hash grids.
   * @param {{nodes: Array<object>, edges: Array<object>}} skeleton
   */
  setData(skeleton) {
    if (!this.isSupported()) return;
    const gl = this._gl;
    const rawNodes = Array.isArray(skeleton && skeleton.nodes) ? skeleton.nodes : [];
    const rawEdges = Array.isArray(skeleton && skeleton.edges) ? skeleton.edges : [];

    const nodeCount = rawNodes.length;
    const nodePos = new Float32Array(nodeCount * 2);
    const nodeCol = new Float32Array(nodeCount * 4);
    const nodeSize = new Float32Array(nodeCount);
    const indexedNodes = new Array(nodeCount);
    const nodesById = new Map();

    let minX = Infinity;
    let maxX = -Infinity;
    let minY = Infinity;
    let maxY = -Infinity;

    for (let i = 0; i < nodeCount; i++) {
      const n = rawNodes[i];
      const x = Number(n.x) || 0;
      const y = Number(n.y) || 0;
      const size = Number.isFinite(n.size) ? n.size : DEFAULT_NODE_SIZE;
      const degree = Number(n.degree ?? n._raw?.degree) || 0;
      const rec = {
        ...n,
        x,
        y,
        size,
        degree,
        label: n.label || n.id || "",
      };
      indexedNodes[i] = rec;
      nodesById.set(n.id, rec);

      nodePos[i * 2] = x;
      nodePos[i * 2 + 1] = y;

      const c = parseColor(n.color, DEFAULT_NODE_COLOR);
      nodeCol[i * 4] = c[0];
      nodeCol[i * 4 + 1] = c[1];
      nodeCol[i * 4 + 2] = c[2];
      nodeCol[i * 4 + 3] = c[3];

      nodeSize[i] = size;

      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    }

    this._bounds =
      nodeCount > 0 && Number.isFinite(minX)
        ? { minX, maxX, minY, maxY, valid: true }
        : { minX: 0, maxX: 0, minY: 0, maxY: 0, valid: false };

    const span = this._bounds.valid ? Math.max(1, maxX - minX, maxY - minY) : 512;
    const cellsPerSide = clamp(Math.ceil(Math.sqrt(Math.max(1, nodeCount))), 4, 64);
    const cellSize = Math.max(24, span / cellsPerSide);
    this._gridCellSize = cellSize;

    const nodeGrid = new Map();
    for (let i = 0; i < nodeCount; i++) {
      const n = indexedNodes[i];
      const cx = Math.floor(n.x / cellSize);
      const cy = Math.floor(n.y / cellSize);
      const key = `${cx},${cy}`;
      let bucket = nodeGrid.get(key);
      if (!bucket) {
        bucket = [];
        nodeGrid.set(key, bucket);
      }
      bucket.push(i);
    }

    const edgePosList = [];
    const edgeColList = [];
    const edgeDistList = [];
    const edgeStyleList = [];
    const arrowPosList = [];
    const arrowColList = [];
    const indexedEdges = [];
    const edgesById = new Map();
    const edgeGrid = new Map();
    const globalEdges = [];

    for (let i = 0; i < rawEdges.length; i++) {
      const e = rawEdges[i];
      const srcNode = nodesById.get(e.src);
      const dstNode = nodesById.get(e.dst);
      if (!srcNode || !dstNode) continue;

      const x1 = srcNode.x;
      const y1 = srcNode.y;
      const x2 = dstNode.x;
      const y2 = dstNode.y;
      const dx = x2 - x1;
      const dy = y2 - y1;
      const len = Math.hypot(dx, dy);

      const c = parseColor(e.color, DEFAULT_EDGE_COLOR);
      const styleCode = encodeEdgeStyle(e.style);

      edgePosList.push(x1, y1, x2, y2);
      edgeColList.push(c[0], c[1], c[2], c[3], c[0], c[1], c[2], c[3]);
      edgeDistList.push(0.0, len);
      edgeStyleList.push(styleCode, styleCode);

      if (e.dir !== "symmetric" && len > 1e-3) {
        const ux = dx / len;
        const uy = dy / len;
        const px = -uy;
        const py = ux;
        const pullback = Math.min(len * 0.35, dstNode.size * 0.6 + 2.0);
        const arrowLen = Math.min(len * 0.4, 10.0);
        const arrowHalfW = arrowLen * 0.44;
        const tx = x2 - ux * pullback;
        const ty = y2 - uy * pullback;
        const bx = tx - ux * arrowLen;
        const by = ty - uy * arrowLen;
        const lx = bx + px * arrowHalfW;
        const ly = by + py * arrowHalfW;
        const rx = bx - px * arrowHalfW;
        const ry = by - py * arrowHalfW;
        const aa = Math.max(c[3], 0.85);
        arrowPosList.push(tx, ty, lx, ly, rx, ry);
        arrowColList.push(c[0], c[1], c[2], aa, c[0], c[1], c[2], aa, c[0], c[1], c[2], aa);
      }

      const edgeIdx = indexedEdges.length;
      const edgeRec = { ...e, x1, y1, x2, y2 };
      indexedEdges.push(edgeRec);
      if (e.id) edgesById.set(e.id, edgeRec);

      const minCx = Math.floor(Math.min(x1, x2) / cellSize);
      const maxCx = Math.floor(Math.max(x1, x2) / cellSize);
      const minCy = Math.floor(Math.min(y1, y2) / cellSize);
      const maxCy = Math.floor(Math.max(y1, y2) / cellSize);
      const spanCells = (maxCx - minCx + 1) * (maxCy - minCy + 1);
      if (spanCells > MAX_EDGE_GRID_CELLS) {
        globalEdges.push(edgeIdx);
      } else {
        for (let cx = minCx; cx <= maxCx; cx++) {
          for (let cy = minCy; cy <= maxCy; cy++) {
            const key = `${cx},${cy}`;
            let bucket = edgeGrid.get(key);
            if (!bucket) {
              bucket = [];
              edgeGrid.set(key, bucket);
            }
            bucket.push(edgeIdx);
          }
        }
      }
    }

    this._nodes = indexedNodes;
    this._nodesById = nodesById;
    this._hubOrder = indexedNodes
      .slice()
      .sort((a, b) => (b.degree || 0) - (a.degree || 0));
    this._edges = indexedEdges;
    this._edgesById = edgesById;
    this._nodeGrid = nodeGrid;
    this._edgeGrid = edgeGrid;
    this._globalEdges = globalEdges;

    this._nodeCount = nodeCount;
    this._edgeVertexCount = edgePosList.length / 2;
    this._arrowVertexCount = arrowPosList.length / 2;

    gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.edgePos);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(edgePosList), gl.STATIC_DRAW);

    gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.edgeCol);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(edgeColList), gl.STATIC_DRAW);

    gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.edgeDist);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(edgeDistList), gl.STATIC_DRAW);

    gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.edgeStyle);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(edgeStyleList), gl.STATIC_DRAW);

    gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.arrowPos);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(arrowPosList), gl.STATIC_DRAW);

    gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.arrowCol);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(arrowColList), gl.STATIC_DRAW);

    gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.nodePos);
    gl.bufferData(gl.ARRAY_BUFFER, nodePos, gl.STATIC_DRAW);

    gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.nodeCol);
    gl.bufferData(gl.ARRAY_BUFFER, nodeCol, gl.STATIC_DRAW);

    gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.nodeSize);
    gl.bufferData(gl.ARRAY_BUFFER, nodeSize, gl.STATIC_DRAW);
  }

  /**
   * Pick the nearest node to viewport `(clientX, clientY)` using the spatial hash grid.
   * @param {number} clientX
   * @param {number} clientY
   * @param {number} [radiusPx=16]
   * @returns {object|null}
   */
  pickNodeAt(clientX, clientY, radiusPx = 16) {
    if (!this._canvas || this._nodes.length === 0) return null;
    const rect = this._canvas.getBoundingClientRect();
    const mx = clientX - rect.left;
    const my = clientY - rect.top;
    const z = Math.max(this._zoom || 1, 0.05);
    const wx = (mx - this._panX) / z;
    const wy = (my - this._panY) / z;
    const worldR = radiusPx / z;
    const searchR = worldR + 16 / z;
    const cellSize = this._gridCellSize;

    const minCx = Math.floor((wx - searchR) / cellSize);
    const maxCx = Math.floor((wx + searchR) / cellSize);
    const minCy = Math.floor((wy - searchR) / cellSize);
    const maxCy = Math.floor((wy + searchR) / cellSize);

    let best = null;
    let bestDistSq = Infinity;
    const zoomScale = clamp(Math.sqrt(z), 0.6, 2.5);

    for (let cx = minCx; cx <= maxCx; cx++) {
      for (let cy = minCy; cy <= maxCy; cy++) {
        const bucket = this._nodeGrid.get(`${cx},${cy}`);
        if (!bucket) continue;
        for (let i = 0; i < bucket.length; i++) {
          const n = this._nodes[bucket[i]];
          const visualRWorld = (n.size * 0.5 * zoomScale) / z;
          const hitR = Math.max(worldR, visualRWorld + 3 / z);
          const dx = n.x - wx;
          const dy = n.y - wy;
          const d2 = dx * dx + dy * dy;
          if (d2 <= hitR * hitR && d2 < bestDistSq) {
            bestDistSq = d2;
            best = n;
          }
        }
      }
    }
    return best;
  }

  /**
   * Pick the nearest edge segment to viewport `(clientX, clientY)` using the spatial hash grid.
   * @param {number} clientX
   * @param {number} clientY
   * @param {number} [tolerancePx=8]
   * @returns {object|null}
   */
  pickEdgeAt(clientX, clientY, tolerancePx = 8) {
    if (!this._canvas || this._edges.length === 0) return null;
    const rect = this._canvas.getBoundingClientRect();
    const mx = clientX - rect.left;
    const my = clientY - rect.top;
    const z = Math.max(this._zoom || 1, 0.05);
    const wx = (mx - this._panX) / z;
    const wy = (my - this._panY) / z;
    const tol = tolerancePx / z;
    const tolSq = tol * tol;
    const cellSize = this._gridCellSize;

    const minCx = Math.floor((wx - tol) / cellSize);
    const maxCx = Math.floor((wx + tol) / cellSize);
    const minCy = Math.floor((wy - tol) / cellSize);
    const maxCy = Math.floor((wy + tol) / cellSize);

    let best = null;
    let bestDistSq = tolSq;
    const checked = new Set();

    const checkEdge = (edgeIdx) => {
      if (checked.has(edgeIdx)) return;
      checked.add(edgeIdx);
      const e = this._edges[edgeIdx];
      const d2 = pointToSegmentDistSq(wx, wy, e.x1, e.y1, e.x2, e.y2);
      if (d2 <= bestDistSq) {
        bestDistSq = d2;
        best = e;
      }
    };

    for (let cx = minCx; cx <= maxCx; cx++) {
      for (let cy = minCy; cy <= maxCy; cy++) {
        const bucket = this._edgeGrid.get(`${cx},${cy}`);
        if (!bucket) continue;
        for (let i = 0; i < bucket.length; i++) {
          checkEdge(bucket[i]);
        }
      }
    }
    for (let i = 0; i < this._globalEdges.length; i++) {
      checkEdge(this._globalEdges[i]);
    }
    return best;
  }

  /**
   * Adjust pan and zoom so all loaded nodes fit inside the viewport.
   * @param {number} [padding=40] Viewport padding in CSS pixels.
   */
  fit(padding = 40) {
    if (!this.isSupported() || !this._bounds.valid) return;
    this._syncSize();
    const width = this._canvas.clientWidth || 1;
    const height = this._canvas.clientHeight || 1;
    const spanX = Math.max(1, this._bounds.maxX - this._bounds.minX);
    const spanY = Math.max(1, this._bounds.maxY - this._bounds.minY);
    const availW = Math.max(1, width - padding * 2);
    const availH = Math.max(1, height - padding * 2);

    const zoom = Math.min(availW / spanX, availH / spanY);
    this._zoom = clamp(zoom, this._minZoom, this._maxZoom);

    const centerX = (this._bounds.minX + this._bounds.maxX) * 0.5;
    const centerY = (this._bounds.minY + this._bounds.maxY) * 0.5;
    this._panX = width * 0.5 - centerX * this._zoom;
    this._panY = height * 0.5 - centerY * this._zoom;
    this.render();
  }

  /**
   * Render the current graph skeleton in WebGL and sync the 2D label/halo overlay.
   */
  render() {
    if (!this.isSupported()) return;
    const gl = this._gl;
    this._syncSize();

    const cssWidth = this._canvas.clientWidth || 1;
    const cssHeight = this._canvas.clientHeight || 1;
    const dpr = (typeof window !== "undefined" && window.devicePixelRatio) || 1;

    gl.viewport(0, 0, this._canvas.width, this._canvas.height);
    gl.clearColor(this._bgColor[0], this._bgColor[1], this._bgColor[2], this._bgColor[3]);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);

    // 1. Draw edges (solid, dashed, dotted in screen pixels)
    if (this._edgeVertexCount > 0) {
      const loc = this._locs.edge;
      gl.useProgram(this._edgeProgram);
      gl.uniform2f(loc.u_resolution, cssWidth, cssHeight);
      gl.uniform2f(loc.u_pan, this._panX, this._panY);
      gl.uniform1f(loc.u_zoom, this._zoom);

      gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.edgePos);
      gl.enableVertexAttribArray(loc.a_position);
      gl.vertexAttribPointer(loc.a_position, 2, gl.FLOAT, false, 0, 0);

      gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.edgeCol);
      gl.enableVertexAttribArray(loc.a_color);
      gl.vertexAttribPointer(loc.a_color, 4, gl.FLOAT, false, 0, 0);

      gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.edgeDist);
      gl.enableVertexAttribArray(loc.a_lineDist);
      gl.vertexAttribPointer(loc.a_lineDist, 1, gl.FLOAT, false, 0, 0);

      gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.edgeStyle);
      gl.enableVertexAttribArray(loc.a_style);
      gl.vertexAttribPointer(loc.a_style, 1, gl.FLOAT, false, 0, 0);

      gl.drawArrays(gl.LINES, 0, this._edgeVertexCount);

      gl.disableVertexAttribArray(loc.a_lineDist);
      gl.disableVertexAttribArray(loc.a_style);
    }

    // 2. Draw directed edge arrowheads in one batched triangle pass
    if (this._arrowVertexCount > 0) {
      const loc = this._locs.arrow;
      gl.useProgram(this._arrowProgram);
      gl.uniform2f(loc.u_resolution, cssWidth, cssHeight);
      gl.uniform2f(loc.u_pan, this._panX, this._panY);
      gl.uniform1f(loc.u_zoom, this._zoom);

      gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.arrowPos);
      gl.enableVertexAttribArray(loc.a_position);
      gl.vertexAttribPointer(loc.a_position, 2, gl.FLOAT, false, 0, 0);

      gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.arrowCol);
      gl.enableVertexAttribArray(loc.a_color);
      gl.vertexAttribPointer(loc.a_color, 4, gl.FLOAT, false, 0, 0);

      gl.drawArrays(gl.TRIANGLES, 0, this._arrowVertexCount);
    }

    // 3. Draw nodes
    if (this._nodeCount > 0) {
      const loc = this._locs.node;
      gl.useProgram(this._nodeProgram);
      gl.uniform2f(loc.u_resolution, cssWidth, cssHeight);
      gl.uniform2f(loc.u_pan, this._panX, this._panY);
      gl.uniform1f(loc.u_zoom, this._zoom);
      gl.uniform1f(loc.u_dpr, dpr);

      gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.nodePos);
      gl.enableVertexAttribArray(loc.a_position);
      gl.vertexAttribPointer(loc.a_position, 2, gl.FLOAT, false, 0, 0);

      gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.nodeCol);
      gl.enableVertexAttribArray(loc.a_color);
      gl.vertexAttribPointer(loc.a_color, 4, gl.FLOAT, false, 0, 0);

      gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.nodeSize);
      gl.enableVertexAttribArray(loc.a_size);
      gl.vertexAttribPointer(loc.a_size, 1, gl.FLOAT, false, 0, 0);

      gl.drawArrays(gl.POINTS, 0, this._nodeCount);
      gl.disableVertexAttribArray(loc.a_size);
    }

    // 4. Draw synchronized 2D overlay (Delta halos, selection/hover rings, collision-culled labels)
    this._renderOverlay(cssWidth, cssHeight, dpr);
  }

  _renderOverlay(cssWidth, cssHeight, dpr) {
    const ctx = this._labelCtx;
    if (!ctx || !this._labelCanvas) return;

    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, cssWidth, cssHeight);

    const z = this._zoom;
    const panX = this._panX;
    const panY = this._panY;
    const zoomScale = clamp(Math.sqrt(z), 0.6, 2.5);
    const nodeScreenR = (n) => Math.max(1.5, n.size * 0.5 * zoomScale);
    const preview = this._deltaPreview;

    // Highlight hovered/selected edge
    const theme = this._theme;
    const edgeTargets = [
      { id: this._hoveredId, color: theme.hoverEdgeColor, width: 2.5 },
      { id: this._selectedId, color: theme.selectedColor, width: 3.0 },
    ];
    for (const et of edgeTargets) {
      if (!et.id) continue;
      const e = this._edgesById.get(et.id);
      if (!e) continue;
      const sx1 = e.x1 * z + panX;
      const sy1 = e.y1 * z + panY;
      const sx2 = e.x2 * z + panX;
      const sy2 = e.y2 * z + panY;
      ctx.save();
      ctx.strokeStyle = et.color;
      ctx.lineWidth = et.width;
      if (e.style === "dashed") ctx.setLineDash([8, 5]);
      else if (e.style === "dotted") ctx.setLineDash([2.5, 4.5]);
      ctx.beginPath();
      ctx.moveTo(sx1, sy1);
      ctx.lineTo(sx2, sy2);
      ctx.stroke();
      ctx.restore();
    }

    // Delta Studio preview halos on nodes
    if (preview) {
      const drawHalo = (id, kind) => {
        const n = this._nodesById.get(id);
        if (!n) return;
        const sx = n.x * z + panX;
        const sy = n.y * z + panY;
        const r = nodeScreenR(n);
        if (sx < -40 || sx > cssWidth + 40 || sy < -40 || sy > cssHeight + 40) return;
        ctx.save();
        if (kind === "conflict") {
          ctx.beginPath();
          ctx.arc(sx, sy, r + 6, 0, Math.PI * 2);
          ctx.strokeStyle = "rgba(239, 68, 68, 0.35)";
          ctx.lineWidth = 8;
          ctx.stroke();
          ctx.beginPath();
          ctx.arc(sx, sy, r + 3, 0, Math.PI * 2);
          ctx.strokeStyle = "#ef4444";
          ctx.lineWidth = 2.5;
          ctx.stroke();
        } else if (kind === "updated") {
          ctx.beginPath();
          ctx.arc(sx, sy, r + 3, 0, Math.PI * 2);
          ctx.strokeStyle = "#f59e0b";
          ctx.lineWidth = 2.5;
          ctx.stroke();
        } else if (kind === "added") {
          ctx.beginPath();
          ctx.setLineDash([4, 3]);
          ctx.arc(sx, sy, r + 3, 0, Math.PI * 2);
          ctx.strokeStyle = "#22c55e";
          ctx.lineWidth = 2.5;
          ctx.stroke();
        }
        ctx.restore();
      };
      for (const id of preview.added) drawHalo(id, "added");
      for (const id of preview.updated) drawHalo(id, "updated");
      for (const id of preview.conflict) drawHalo(id, "conflict");
    }

    // Selected & hovered node rings
    if (this._hoveredId) {
      const n = this._nodesById.get(this._hoveredId);
      if (n) {
        const sx = n.x * z + panX;
        const sy = n.y * z + panY;
        const r = nodeScreenR(n);
        ctx.save();
        ctx.beginPath();
        ctx.arc(sx, sy, r + 3.5, 0, Math.PI * 2);
        ctx.strokeStyle = theme.hoverRingColor;
        ctx.lineWidth = 2;
        ctx.stroke();
        ctx.restore();
      }
    }
    if (this._selectedId) {
      const n = this._nodesById.get(this._selectedId);
      if (n) {
        const sx = n.x * z + panX;
        const sy = n.y * z + panY;
        const r = nodeScreenR(n);
        ctx.save();
        ctx.beginPath();
        ctx.arc(sx, sy, r + 3.5, 0, Math.PI * 2);
        ctx.strokeStyle = theme.selectedColor;
        ctx.lineWidth = 2.5;
        ctx.stroke();
        ctx.restore();
      }
    }

    // Collision-culled text labels (priority: hovered > selected > preview > top-degree hubs)
    const candidates = [];
    const seen = new Set();
    const pushNode = (node, color, priority) => {
      if (!node || seen.has(node.id)) return;
      seen.add(node.id);
      candidates.push({ node, color, priority });
    };

    if (this._hoveredId) pushNode(this._nodesById.get(this._hoveredId), theme.hoverTextColor, 3);
    if (this._selectedId) pushNode(this._nodesById.get(this._selectedId), theme.selectedColor, 2);
    if (preview) {
      for (const id of preview.conflict) pushNode(this._nodesById.get(id), theme.deltaConflictText, 2);
      for (const id of preview.updated) pushNode(this._nodesById.get(id), theme.deltaUpdatedText, 2);
      for (const id of preview.added) pushNode(this._nodesById.get(id), theme.deltaAddedText, 2);
    }
    const maxHubInspect = Math.min(this._hubOrder.length, 320);
    for (let i = 0; i < maxHubInspect; i++) {
      pushNode(this._hubOrder[i], theme.hubLabelColor, 1);
    }

    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    ctx.lineJoin = "round";

    const placed = [];
    let drawn = 0;

    for (let i = 0; i < candidates.length && drawn < MAX_OVERLAY_LABELS; i++) {
      const { node, color, priority } = candidates[i];
      const sx = node.x * z + panX;
      const sy = node.y * z + panY;
      if (sx < -80 || sx > cssWidth + 80 || sy < -40 || sy > cssHeight + 40) continue;

      const label = truncateLabel(node.label || node.id, 30);
      if (!label) continue;

      const r = nodeScreenR(node);
      const isEmphasized = priority >= 2;
      ctx.font = isEmphasized
        ? "600 11px Inter, -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif"
        : "500 10px Inter, -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif";
      const metrics = ctx.measureText(label);
      const tw = metrics.width;
      const th = isEmphasized ? 13 : 12;
      const padX = 4;
      const padY = 2;
      const ly = sy + r + 4;

      const box = {
        x1: sx - tw * 0.5 - padX,
        y1: ly - padY,
        x2: sx + tw * 0.5 + padX,
        y2: ly + th + padY,
      };
      if (box.x2 < 0 || box.x1 > cssWidth || box.y2 < 0 || box.y1 > cssHeight) continue;

      let overlaps = false;
      for (let j = 0; j < placed.length; j++) {
        if (boxesOverlap(box, placed[j])) {
          overlaps = true;
          break;
        }
      }
      if (overlaps) continue;

      placed.push(box);
      drawn += 1;

      ctx.strokeStyle = theme.labelOutlineColor;
      ctx.lineWidth = 3.5;
      ctx.strokeText(label, sx, ly);
      ctx.fillStyle = color;
      ctx.fillText(label, sx, ly);
    }

    // Crisp relation label on hovered or selected edge midpoint
    const activeEdgeId = this._hoveredId || this._selectedId;
    const activeEdge = activeEdgeId ? this._edgesById.get(activeEdgeId) : null;
    if (activeEdge && activeEdge.rel) {
      const mx = ((activeEdge.x1 + activeEdge.x2) * 0.5) * z + panX;
      const my = ((activeEdge.y1 + activeEdge.y2) * 0.5) * z + panY;
      if (mx >= -40 && mx <= cssWidth + 40 && my >= -20 && my <= cssHeight + 20) {
        const text = truncateLabel(activeEdge.rel, 28);
        ctx.font = "600 10px ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace";
        const tw = ctx.measureText(text).width;
        ctx.fillStyle = theme.labelPillBg;
        ctx.fillRect(mx - tw * 0.5 - 4, my - 7, tw + 8, 14);
        ctx.fillStyle = this._hoveredId === activeEdge.id ? theme.hoverTextColor : theme.labelPillText;
        ctx.textBaseline = "middle";
        ctx.fillText(text, mx, my);
      }
    }
  }

  /**
   * Update theme colors (background clear color + 2D overlay palette) and repaint.
   */
  setTheme(theme = {}) {
    if (!theme || typeof theme !== "object") return;
    this._theme = { ...this._theme, ...theme };
    if (theme.bgHex || theme.backgroundColor) {
      this._bgColor = parseColor(theme.backgroundColor || theme.bgHex, this._bgColor);
    }
    this.render();
  }

  /**
   * Synchronize backing buffer sizes (including devicePixelRatio changes) and repaint.
   */
  resize() {
    if (!this.isSupported()) return;
    this._syncSize();
    this.render();
  }

  /**
   * Return hit-test tolerances adapted to pointer coarseness.
   * @param {string} [pointerType="mouse"]
   * @returns {{nodeRadiusPx: number, edgeTolerancePx: number}}
   */
  getPickTolerance(pointerType = "mouse") {
    if (pointerType === "touch") {
      return { nodeRadiusPx: 24, edgeTolerancePx: 14 };
    }
    return { nodeRadiusPx: 16, edgeTolerancePx: 8 };
  }

  /**
   * Release WebGL resources, remove listeners, and detach owned canvases.
   */
  destroy() {
    if (this._destroyed) return;
    this._destroyed = true;
    this._supported = false;

    if (this._resizeObserver) {
      this._resizeObserver.disconnect();
      this._resizeObserver = null;
    }

    if (this._canvas) {
      this._canvas.removeEventListener("pointerdown", this._onPointerDown);
      this._canvas.removeEventListener("pointermove", this._onPointerMove);
      this._canvas.removeEventListener("pointerup", this._onPointerUp);
      this._canvas.removeEventListener("pointercancel", this._onPointerCancel);
      this._canvas.removeEventListener("mousedown", this._onMouseDown);
      this._canvas.removeEventListener("wheel", this._onWheel);
    }
    if (typeof window !== "undefined") {
      window.removeEventListener("resize", this._onWindowResize);
      window.removeEventListener("mousemove", this._onMouseMove);
      window.removeEventListener("mouseup", this._onMouseUp);
    }
    this._activePointers.clear();

    if (this._gl) {
      const gl = this._gl;
      for (const buf of Object.values(this._buffers)) {
        if (buf) gl.deleteBuffer(buf);
      }
      if (this._edgeProgram) gl.deleteProgram(this._edgeProgram);
      if (this._arrowProgram) gl.deleteProgram(this._arrowProgram);
      if (this._nodeProgram) gl.deleteProgram(this._nodeProgram);
      this._gl = null;
    }

    this._buffers = {};
    this._locs = {};
    this._edgeProgram = null;
    this._arrowProgram = null;
    this._nodeProgram = null;

    if (this._labelCanvas && this._labelCanvas.parentNode) {
      this._labelCanvas.parentNode.removeChild(this._labelCanvas);
    }
    this._labelCanvas = null;
    this._labelCtx = null;

    if (this._ownsCanvas && this._canvas && this._canvas.parentNode) {
      this._canvas.parentNode.removeChild(this._canvas);
    }
    if (this._mutatedParentPosition && this._parentEl && this._parentEl.style) {
      this._parentEl.style.position = this._prevParentPosition;
    }
    this._mutatedParentPosition = false;
    this._parentEl = null;
    this._canvas = null;

    this._nodes = [];
    this._nodesById.clear();
    this._hubOrder = [];
    this._edges = [];
    this._edgesById.clear();
    this._nodeGrid.clear();
    this._edgeGrid.clear();
    this._globalEdges = [];
  }

  _syncSize() {
    if (!this._canvas) return;
    const dpr = (typeof window !== "undefined" && window.devicePixelRatio) || 1;
    const targetW = Math.max(1, Math.round((this._canvas.clientWidth || 1) * dpr));
    const targetH = Math.max(1, Math.round((this._canvas.clientHeight || 1) * dpr));
    const dprChanged = dpr !== this._lastDpr;
    this._lastDpr = dpr;
    if (dprChanged || this._canvas.width !== targetW || this._canvas.height !== targetH) {
      this._canvas.width = targetW;
      this._canvas.height = targetH;
    }
    if (
      this._labelCanvas &&
      (dprChanged || this._labelCanvas.width !== targetW || this._labelCanvas.height !== targetH)
    ) {
      this._labelCanvas.width = targetW;
      this._labelCanvas.height = targetH;
    }
  }

  _handleWindowResize() {
    if (this._destroyed || !this.isSupported()) return;
    const dpr = (typeof window !== "undefined" && window.devicePixelRatio) || 1;
    if (dpr !== this._lastDpr) {
      this.resize();
    }
  }

  _handlePointerDown(event) {
    if (event.pointerType === "mouse" && event.button !== 0) return;
    if (this._activePointers.size === 0) {
      this._hadMultiTouch = false;
      this._pointerMaxMove = 0;
    }
    this._activePointers.set(event.pointerId, {
      x: event.clientX,
      y: event.clientY,
      startX: event.clientX,
      startY: event.clientY,
      pointerType: event.pointerType || "mouse",
    });
    if (this._activePointers.size >= 2) {
      this._hadMultiTouch = true;
    }
    this._isDragging = false;
    try {
      this._canvas?.setPointerCapture?.(event.pointerId);
    } catch {
      // Ignore synthetic PointerEvents without active browser capture state
    }
  }

  _handlePointerMove(event) {
    const prev = this._activePointers.get(event.pointerId);
    if (!prev) return;

    const moveFromStart = Math.hypot(event.clientX - prev.startX, event.clientY - prev.startY);
    if (moveFromStart > this._pointerMaxMove) {
      this._pointerMaxMove = moveFromStart;
    }

    if (this._activePointers.size === 1) {
      const dx = event.clientX - prev.x;
      const dy = event.clientY - prev.y;
      prev.x = event.clientX;
      prev.y = event.clientY;
      if (dx !== 0 || dy !== 0) {
        this._panX += dx;
        this._panY += dy;
        this.render();
      }
      return;
    }

    if (this._activePointers.size === 2 && this._canvas) {
      const entries = Array.from(this._activePointers.entries());
      const [idA, ptA] = entries[0];
      const [idB, ptB] = entries[1];

      const prevMx = (ptA.x + ptB.x) * 0.5;
      const prevMy = (ptA.y + ptB.y) * 0.5;
      const prevDist = Math.hypot(ptB.x - ptA.x, ptB.y - ptA.y);

      prev.x = event.clientX;
      prev.y = event.clientY;

      const currA = idA === event.pointerId ? prev : ptA;
      const currB = idB === event.pointerId ? prev : ptB;
      const currMx = (currA.x + currB.x) * 0.5;
      const currMy = (currA.y + currB.y) * 0.5;
      const currDist = Math.hypot(currB.x - currA.x, currB.y - currA.y);

      const rect = this._canvas.getBoundingClientRect();
      const prevLocalX = prevMx - rect.left;
      const prevLocalY = prevMy - rect.top;
      const currLocalX = currMx - rect.left;
      const currLocalY = currMy - rect.top;

      if (prevDist > 1e-3 && currDist > 1e-3) {
        const factor = currDist / prevDist;
        const nextZoom = clamp(this._zoom * factor, this._minZoom, this._maxZoom);
        const scale = nextZoom / this._zoom;
        this._panX = currLocalX - (prevLocalX - this._panX) * scale;
        this._panY = currLocalY - (prevLocalY - this._panY) * scale;
        this._zoom = nextZoom;
      } else {
        this._panX += currLocalX - prevLocalX;
        this._panY += currLocalY - prevLocalY;
      }
      this.render();
      return;
    }

    prev.x = event.clientX;
    prev.y = event.clientY;
  }

  _handlePointerUp(event) {
    const prev = this._activePointers.get(event.pointerId);
    if (!prev) return;
    const totalMove = Math.max(
      this._pointerMaxMove,
      Math.hypot(event.clientX - prev.startX, event.clientY - prev.startY)
    );
    const wasTap = !this._hadMultiTouch && this._activePointers.size === 1 && totalMove < 8;
    const pointerType = prev.pointerType || event.pointerType || "mouse";

    this._activePointers.delete(event.pointerId);
    try {
      this._canvas?.releasePointerCapture?.(event.pointerId);
    } catch {
      // Ignore synthetic PointerEvents
    }
    if (this._activePointers.size === 0) {
      this._hadMultiTouch = false;
      this._pointerMaxMove = 0;
    }

    if (wasTap && this._canvas && typeof CustomEvent === "function") {
      const tol = this.getPickTolerance(pointerType);
      const detail = {
        clientX: event.clientX,
        clientY: event.clientY,
        pointerType,
        nodeRadiusPx: tol.nodeRadiusPx,
        edgeTolerancePx: tol.edgeTolerancePx,
      };
      if (typeof this._options?.onTap === "function") {
        this._options.onTap(detail);
      }
      this._canvas.dispatchEvent(new CustomEvent("knowgraph:tap", { detail }));
    }
  }

  _handlePointerCancel(event) {
    this._activePointers.delete(event.pointerId);
    if (this._activePointers.size === 0) {
      this._hadMultiTouch = false;
      this._pointerMaxMove = 0;
    }
    try {
      this._canvas?.releasePointerCapture?.(event.pointerId);
    } catch {
      // Ignore
    }
  }

  _handleMouseDown(event) {
    if (this._activePointers.size > 0) return;
    if (event.button !== 0) return;
    this._isDragging = true;
    this._lastX = event.clientX;
    this._lastY = event.clientY;
  }

  _handleMouseMove(event) {
    if (!this._isDragging || this._activePointers.size > 0) return;
    const dx = event.clientX - this._lastX;
    const dy = event.clientY - this._lastY;
    this._lastX = event.clientX;
    this._lastY = event.clientY;
    this._panX += dx;
    this._panY += dy;
    this.render();
  }

  _handleMouseUp() {
    this._isDragging = false;
  }

  _handleWheel(event) {
    event.preventDefault();
    if (!this._canvas) return;
    const rect = this._canvas.getBoundingClientRect();
    const mx = event.clientX - rect.left;
    const my = event.clientY - rect.top;

    const factor = event.deltaY < 0 ? 1.12 : 1 / 1.12;
    const nextZoom = clamp(this._zoom * factor, this._minZoom, this._maxZoom);
    const scale = nextZoom / this._zoom;

    this._panX = mx - (mx - this._panX) * scale;
    this._panY = my - (my - this._panY) * scale;
    this._zoom = nextZoom;
    this.render();
  }
}
