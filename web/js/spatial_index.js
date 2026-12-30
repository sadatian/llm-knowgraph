//! Flat typed-array uniform spatial grid for O(1) hover, click, and marquee hit-testing.

export class SpatialIndex {
  constructor() {
    this.count = 0;
    this.minX = 0;
    this.minY = 0;
    this.invCell = 1;
    this.cols = 1;
    this.rows = 1;
    this.cellOffsets = new Int32Array(0);
    this.items = new Int32Array(0);
    this.x = new Float32Array(0);
    this.y = new Float32Array(0);
    this.radii = new Float32Array(0);
  }

  build(x, y, radii, count) {
    this.count = count;
    this.x = x;
    this.y = y;
    this.radii = radii;
    if (count === 0) {
      this.cols = 1;
      this.rows = 1;
      this.cellOffsets = new Int32Array(2);
      this.items = new Int32Array(0);
      return;
    }

    let minX = Infinity;
    let maxX = -Infinity;
    let minY = Infinity;
    let maxY = -Infinity;
    let maxR = 4;
    for (let i = 0; i < count; i += 1) {
      const px = x[i];
      const py = y[i];
      const r = radii[i];
      if (px < minX) minX = px;
      if (px > maxX) maxX = px;
      if (py < minY) minY = py;
      if (py > maxY) maxY = py;
      if (r > maxR) maxR = r;
    }
    const pad = maxR * 2 + 10;
    minX -= pad; minY -= pad; maxX += pad; maxY += pad;
    const width = Math.max(1, maxX - minX);
    const height = Math.max(1, maxY - minY);
    const targetCells = Math.max(16, Math.min(8192, count * 2));
    const cellSize = Math.max(maxR * 2.5, Math.sqrt((width * height) / targetCells));
    const cols = Math.max(1, Math.min(256, Math.ceil(width / cellSize)));
    const rows = Math.max(1, Math.min(256, Math.ceil(height / cellSize)));
    const numCells = cols * rows;
    const invCell = 1 / cellSize;

    const counts = new Int32Array(numCells);
    const cellOf = new Int32Array(count);
    for (let i = 0; i < count; i += 1) {
      let cx = Math.floor((x[i] - minX) * invCell);
      let cy = Math.floor((y[i] - minY) * invCell);
      if (cx < 0) cx = 0; else if (cx >= cols) cx = cols - 1;
      if (cy < 0) cy = 0; else if (cy >= rows) cy = rows - 1;
      const cid = cy * cols + cx;
      cellOf[i] = cid;
      counts[cid] += 1;
    }

    const offsets = new Int32Array(numCells + 1);
    let acc = 0;
    for (let c = 0; c < numCells; c += 1) {
      offsets[c] = acc;
      acc += counts[c];
    }
    offsets[numCells] = acc;

    const cursor = offsets.slice(0, numCells);
    const items = new Int32Array(count);
    for (let i = 0; i < count; i += 1) {
      const cid = cellOf[i];
      items[cursor[cid]++] = i;
    }

    this.minX = minX;
    this.minY = minY;
    this.invCell = invCell;
    this.cols = cols;
    this.rows = rows;
    this.cellOffsets = offsets;
    this.items = items;
  }

  /**
   * Hit-test a world coordinate `(wx, wy)` with extra pick padding in world units.
   * Returns node index or `-1`.
   */
  hitTest(wx, wy, worldPad = 4) {
    if (this.count === 0) return -1;
    const searchSpan = Math.max(worldPad * 2, 24);
    let c0 = Math.floor((wx - searchSpan - this.minX) * this.invCell);
    let c1 = Math.floor((wx + searchSpan - this.minX) * this.invCell);
    let r0 = Math.floor((wy - searchSpan - this.minY) * this.invCell);
    let r1 = Math.floor((wy + searchSpan - this.minY) * this.invCell);
    if (c0 < 0) c0 = 0; if (c1 >= this.cols) c1 = this.cols - 1;
    if (r0 < 0) r0 = 0; if (r1 >= this.rows) r1 = this.rows - 1;

    let bestIdx = -1;
    let bestScore = Infinity;
    for (let r = r0; r <= r1; r += 1) {
      const rowBase = r * this.cols;
      for (let c = c0; c <= c1; c += 1) {
        const cid = rowBase + c;
        const start = this.cellOffsets[cid];
        const end = this.cellOffsets[cid + 1];
        for (let k = start; k < end; k += 1) {
          const ni = this.items[k];
          const dx = wx - this.x[ni];
          const dy = wy - this.y[ni];
          const hitR = this.radii[ni] + worldPad;
          const d2 = dx * dx + dy * dy;
          if (d2 <= hitR * hitR) {
            const norm = d2 / (hitR * hitR);
            if (norm < bestScore) {
              bestScore = norm;
              bestIdx = ni;
            }
          }
        }
      }
    }
    return bestIdx;
  }

  /**
   * Return node indices inside a world-space rectangle.
   */
  queryBox(x0, y0, x1, y1) {
    if (this.count === 0) return [];
    const lx = Math.min(x0, x1);
    const rx = Math.max(x0, x1);
    const ty = Math.min(y0, y1);
    const by = Math.max(y0, y1);
    let c0 = Math.floor((lx - this.minX) * this.invCell);
    let c1 = Math.floor((rx - this.minX) * this.invCell);
    let r0 = Math.floor((ty - this.minY) * this.invCell);
    let r1 = Math.floor((by - this.minY) * this.invCell);
    if (c0 < 0) c0 = 0; if (c1 >= this.cols) c1 = this.cols - 1;
    if (r0 < 0) r0 = 0; if (r1 >= this.rows) r1 = this.rows - 1;

    const hits = [];
    for (let r = r0; r <= r1; r += 1) {
      const rowBase = r * this.cols;
      for (let c = c0; c <= c1; c += 1) {
        const cid = rowBase + c;
        const start = this.cellOffsets[cid];
        const end = this.cellOffsets[cid + 1];
        for (let k = start; k < end; k += 1) {
          const ni = this.items[k];
          const px = this.x[ni];
          const py = this.y[ni];
          if (px >= lx && px <= rx && py >= ty && py <= by) {
            hits.push(ni);
          }
        }
      }
    }
    return hits;
  }
}
