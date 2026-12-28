//! Zero-dependency WebGL graph renderer for large preset AOT layouts (Task 10.1.3).
//! Strict CSP compatible (`script-src 'self'`). No external libraries or eval.

const DEFAULT_NODE_COLOR = [0.23, 0.51, 0.96, 1.0]; // #3b82f6
const DEFAULT_EDGE_COLOR = [0.58, 0.64, 0.72, 0.55]; // #94a3b8
const DEFAULT_BG_COLOR = [0.06, 0.09, 0.16, 1.0]; // #0f172a
const DEFAULT_NODE_SIZE = 6.0;

const EDGE_VERTEX_SHADER = `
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

const EDGE_FRAGMENT_SHADER = `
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

/**
 * Lightweight WebGL graph renderer for preset AOT node/edge coordinates.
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
    this._bgColor = parseColor(options.backgroundColor, DEFAULT_BG_COLOR);
    this._minZoom = Number.isFinite(options.minZoom) ? options.minZoom : 0.05;
    this._maxZoom = Number.isFinite(options.maxZoom) ? options.maxZoom : 12.0;

    this._panX = 0;
    this._panY = 0;
    this._zoom = 1.0;

    this._nodeCount = 0;
    this._edgeVertexCount = 0;
    this._bounds = { minX: 0, maxX: 0, minY: 0, maxY: 0, valid: false };

    this._supported = false;
    this._destroyed = false;
    this._ownsCanvas = false;
    this._gl = null;
    this._canvas = null;

    this._edgeProgram = null;
    this._nodeProgram = null;
    this._buffers = {};
    this._resizeObserver = null;
    this._isDragging = false;
    this._lastX = 0;
    this._lastY = 0;

    this._onMouseDown = this._handleMouseDown.bind(this);
    this._onMouseMove = this._handleMouseMove.bind(this);
    this._onMouseUp = this._handleMouseUp.bind(this);
    this._onWheel = this._handleWheel.bind(this);

    if (typeof document === "undefined" || !target) {
      return;
    }

    if (target.tagName && target.tagName.toLowerCase() === "canvas") {
      this._canvas = target;
    } else {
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
    this._nodeProgram = createProgram(gl, NODE_VERTEX_SHADER, NODE_FRAGMENT_SHADER);
    if (!this._edgeProgram || !this._nodeProgram) {
      this.destroy();
      return;
    }

    this._buffers = {
      edgePos: gl.createBuffer(),
      edgeCol: gl.createBuffer(),
      nodePos: gl.createBuffer(),
      nodeCol: gl.createBuffer(),
      nodeSize: gl.createBuffer(),
    };

    this._supported = true;
    this._syncSize();

    if (typeof ResizeObserver !== "undefined") {
      this._resizeObserver = new ResizeObserver(() => {
        if (!this._destroyed) {
          this._syncSize();
          this.render();
        }
      });
      this._resizeObserver.observe(this._canvas);
    }

    if (options.enableInteractions !== false) {
      this._canvas.addEventListener("mousedown", this._onMouseDown);
      window.addEventListener("mousemove", this._onMouseMove);
      window.addEventListener("mouseup", this._onMouseUp);
      this._canvas.addEventListener("wheel", this._onWheel, { passive: false });
    }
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
      this._zoom = Math.max(this._minZoom, Math.min(this._maxZoom, zoom));
    }
  }

  /**
   * Upload preset AOT graph skeleton data to GPU buffers.
   * @param {{nodes: Array<{id: string, x: number, y: number, color?: string|number[], size?: number, label?: string}>, edges: Array<{src: string, dst: string, color?: string|number[]}>}} skeleton
   */
  setData(skeleton) {
    if (!this.isSupported()) return;
    const gl = this._gl;
    const nodes = Array.isArray(skeleton && skeleton.nodes) ? skeleton.nodes : [];
    const edges = Array.isArray(skeleton && skeleton.edges) ? skeleton.edges : [];

    const nodeCount = nodes.length;
    const nodePos = new Float32Array(nodeCount * 2);
    const nodeCol = new Float32Array(nodeCount * 4);
    const nodeSize = new Float32Array(nodeCount);
    const posById = new Map();

    let minX = Infinity;
    let maxX = -Infinity;
    let minY = Infinity;
    let maxY = -Infinity;

    for (let i = 0; i < nodeCount; i++) {
      const n = nodes[i];
      const x = Number(n.x) || 0;
      const y = Number(n.y) || 0;
      posById.set(n.id, [x, y]);

      nodePos[i * 2] = x;
      nodePos[i * 2 + 1] = y;

      const c = parseColor(n.color, DEFAULT_NODE_COLOR);
      nodeCol[i * 4] = c[0];
      nodeCol[i * 4 + 1] = c[1];
      nodeCol[i * 4 + 2] = c[2];
      nodeCol[i * 4 + 3] = c[3];

      nodeSize[i] = Number.isFinite(n.size) ? n.size : DEFAULT_NODE_SIZE;

      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    }

    this._bounds =
      nodeCount > 0 && Number.isFinite(minX)
        ? { minX, maxX, minY, maxY, valid: true }
        : { minX: 0, maxX: 0, minY: 0, maxY: 0, valid: false };

    const edgePosList = [];
    const edgeColList = [];
    for (let i = 0; i < edges.length; i++) {
      const e = edges[i];
      const pSrc = posById.get(e.src);
      const pDst = posById.get(e.dst);
      if (!pSrc || !pDst) continue;
      const c = parseColor(e.color, DEFAULT_EDGE_COLOR);
      edgePosList.push(pSrc[0], pSrc[1], pDst[0], pDst[1]);
      edgeColList.push(c[0], c[1], c[2], c[3], c[0], c[1], c[2], c[3]);
    }

    this._nodeCount = nodeCount;
    this._edgeVertexCount = edgePosList.length / 2;

    gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.edgePos);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(edgePosList), gl.STATIC_DRAW);

    gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.edgeCol);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(edgeColList), gl.STATIC_DRAW);

    gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.nodePos);
    gl.bufferData(gl.ARRAY_BUFFER, nodePos, gl.STATIC_DRAW);

    gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.nodeCol);
    gl.bufferData(gl.ARRAY_BUFFER, nodeCol, gl.STATIC_DRAW);

    gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.nodeSize);
    gl.bufferData(gl.ARRAY_BUFFER, nodeSize, gl.STATIC_DRAW);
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
    this._zoom = Math.max(this._minZoom, Math.min(this._maxZoom, zoom));

    const centerX = (this._bounds.minX + this._bounds.maxX) * 0.5;
    const centerY = (this._bounds.minY + this._bounds.maxY) * 0.5;
    this._panX = width * 0.5 - centerX * this._zoom;
    this._panY = height * 0.5 - centerY * this._zoom;
    this.render();
  }

  /**
   * Render the current graph skeleton using the active pan/zoom transform.
   */
  render() {
    if (!this.isSupported()) return;
    const gl = this._gl;
    this._syncSize();

    const cssWidth = this._canvas.clientWidth || 1;
    const cssHeight = this._canvas.clientHeight || 1;
    const dpr = window.devicePixelRatio || 1;

    gl.viewport(0, 0, this._canvas.width, this._canvas.height);
    gl.clearColor(this._bgColor[0], this._bgColor[1], this._bgColor[2], this._bgColor[3]);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);

    // Draw edges
    if (this._edgeVertexCount > 0) {
      gl.useProgram(this._edgeProgram);
      gl.uniform2f(gl.getUniformLocation(this._edgeProgram, "u_resolution"), cssWidth, cssHeight);
      gl.uniform2f(gl.getUniformLocation(this._edgeProgram, "u_pan"), this._panX, this._panY);
      gl.uniform1f(gl.getUniformLocation(this._edgeProgram, "u_zoom"), this._zoom);

      const posLoc = gl.getAttribLocation(this._edgeProgram, "a_position");
      gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.edgePos);
      gl.enableVertexAttribArray(posLoc);
      gl.vertexAttribPointer(posLoc, 2, gl.FLOAT, false, 0, 0);

      const colLoc = gl.getAttribLocation(this._edgeProgram, "a_color");
      gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.edgeCol);
      gl.enableVertexAttribArray(colLoc);
      gl.vertexAttribPointer(colLoc, 4, gl.FLOAT, false, 0, 0);

      gl.drawArrays(gl.LINES, 0, this._edgeVertexCount);
    }

    // Draw nodes
    if (this._nodeCount > 0) {
      gl.useProgram(this._nodeProgram);
      gl.uniform2f(gl.getUniformLocation(this._nodeProgram, "u_resolution"), cssWidth, cssHeight);
      gl.uniform2f(gl.getUniformLocation(this._nodeProgram, "u_pan"), this._panX, this._panY);
      gl.uniform1f(gl.getUniformLocation(this._nodeProgram, "u_zoom"), this._zoom);
      gl.uniform1f(gl.getUniformLocation(this._nodeProgram, "u_dpr"), dpr);

      const posLoc = gl.getAttribLocation(this._nodeProgram, "a_position");
      gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.nodePos);
      gl.enableVertexAttribArray(posLoc);
      gl.vertexAttribPointer(posLoc, 2, gl.FLOAT, false, 0, 0);

      const colLoc = gl.getAttribLocation(this._nodeProgram, "a_color");
      gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.nodeCol);
      gl.enableVertexAttribArray(colLoc);
      gl.vertexAttribPointer(colLoc, 4, gl.FLOAT, false, 0, 0);

      const sizeLoc = gl.getAttribLocation(this._nodeProgram, "a_size");
      gl.bindBuffer(gl.ARRAY_BUFFER, this._buffers.nodeSize);
      gl.enableVertexAttribArray(sizeLoc);
      gl.vertexAttribPointer(sizeLoc, 1, gl.FLOAT, false, 0, 0);

      gl.drawArrays(gl.POINTS, 0, this._nodeCount);
    }
  }

  /**
   * Release WebGL resources, remove listeners, and detach owned canvas.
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
      this._canvas.removeEventListener("mousedown", this._onMouseDown);
      this._canvas.removeEventListener("wheel", this._onWheel);
    }
    if (typeof window !== "undefined") {
      window.removeEventListener("mousemove", this._onMouseMove);
      window.removeEventListener("mouseup", this._onMouseUp);
    }

    if (this._gl) {
      const gl = this._gl;
      for (const buf of Object.values(this._buffers)) {
        if (buf) gl.deleteBuffer(buf);
      }
      if (this._edgeProgram) gl.deleteProgram(this._edgeProgram);
      if (this._nodeProgram) gl.deleteProgram(this._nodeProgram);
      this._gl = null;
    }

    this._buffers = {};
    this._edgeProgram = null;
    this._nodeProgram = null;

    if (this._ownsCanvas && this._canvas && this._canvas.parentNode) {
      this._canvas.parentNode.removeChild(this._canvas);
    }
    this._canvas = null;
  }

  _syncSize() {
    if (!this._canvas) return;
    const dpr = (typeof window !== "undefined" && window.devicePixelRatio) || 1;
    const targetW = Math.max(1, Math.round((this._canvas.clientWidth || 1) * dpr));
    const targetH = Math.max(1, Math.round((this._canvas.clientHeight || 1) * dpr));
    if (this._canvas.width !== targetW || this._canvas.height !== targetH) {
      this._canvas.width = targetW;
      this._canvas.height = targetH;
    }
  }

  _handleMouseDown(event) {
    if (event.button !== 0) return;
    this._isDragging = true;
    this._lastX = event.clientX;
    this._lastY = event.clientY;
  }

  _handleMouseMove(event) {
    if (!this._isDragging) return;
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
    const nextZoom = Math.max(this._minZoom, Math.min(this._maxZoom, this._zoom * factor));
    const scale = nextZoom / this._zoom;

    this._panX = mx - (mx - this._panX) * scale;
    this._panY = my - (my - this._panY) * scale;
    this._zoom = nextZoom;
    this.render();
  }
}
