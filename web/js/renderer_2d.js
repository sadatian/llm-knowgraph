//! HiDPI Canvas2D fallback renderer providing full visual & interaction parity with WebGL2.

export class Canvas2DRenderer {
  constructor(canvas) {
    this.kind = "canvas2d";
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    this.data = null;
    this.nodeCount = 0;
    this.edgeCount = 0;
    this.currPos = new Float32Array(0);
    this.prevPos = new Float32Array(0);
    this.radii = new Float32Array(0);
    this.colors = new Float32Array(0);
    this.shapes = new Float32Array(0);
    this.edgeColors = new Float32Array(0);
    this.edgeWidths = new Float32Array(0);
    this.edgeStyles = new Float32Array(0);
    this.widthCache = new Map();
    this.width = 1;
    this.height = 1;
    this.dpr = 1;
  }

  resize(width, height, dpr) {
    const pw = Math.max(1, Math.round(width * dpr));
    const ph = Math.max(1, Math.round(height * dpr));
    if (this.canvas.width !== pw || this.canvas.height !== ph) {
      this.canvas.width = pw;
      this.canvas.height = ph;
    }
    this.width = width;
    this.height = height;
    this.dpr = dpr;
  }

  uploadData(data, { radii, colors, shapes, edgeColors, edgeWidths, edgeStyles, prevPositions = null }) {
    this.data = data;
    this.nodeCount = data.nodeCount;
    this.edgeCount = data.edgeCount;
    this.radii = radii;
    this.colors = colors;
    this.shapes = shapes;
    this.edgeColors = edgeColors;
    this.edgeWidths = edgeWidths;
    this.edgeStyles = edgeStyles;
    this.widthCache.clear();
    const pos = new Float32Array(this.nodeCount * 2);
    for (let i = 0; i < this.nodeCount; i += 1) {
      pos[i * 2] = data.nodes.x[i];
      pos[i * 2 + 1] = data.nodes.y[i];
    }
    this.currPos = pos;
    this.prevPos = prevPositions && prevPositions.length === pos.length ? prevPositions : pos;
  }

  updateColors(colors) {
    this.colors = colors;
  }

  updateStates() {}

  render({ panX, panY, zoom, morph, theme, hoveredIdx, selectedIdx, nodeState, edgeState, labelThreshold = 0.68, showLabels = true }) {
    const ctx = this.ctx;
    if (!ctx || !this.data) return;
    const w = this.width;
    const h = this.height;
    ctx.setTransform(this.dpr, 0, 0, this.dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);

    // Cluster boxes
    for (const c of this.data.clusters || []) {
      const x0 = c.minX * zoom + panX + w * 0.5;
      const y0 = c.minY * zoom + panY + h * 0.5;
      const cw = (c.maxX - c.minX) * zoom;
      const ch = (c.maxY - c.minY) * zoom;
      if (x0 + cw < -20 || x0 > w + 20 || y0 + ch < -20 || y0 > h + 20) continue;
      ctx.fillStyle = theme.isDark ? "rgba(56,189,248,0.045)" : "rgba(2,132,199,0.045)";
      ctx.strokeStyle = theme.isDark ? "rgba(148,163,184,0.25)" : "rgba(71,85,105,0.22)";
      ctx.setLineDash([6, 4]);
      ctx.beginPath();
      if (ctx.roundRect) ctx.roundRect(x0, y0, cw, ch, 12);
      else ctx.rect(x0, y0, cw, ch);
      ctx.fill(); ctx.stroke();
      ctx.setLineDash([]);
      ctx.font = "600 12px Inter, system-ui, sans-serif";
      ctx.fillStyle = theme.labelMuted;
      ctx.textAlign = "left";
      ctx.textBaseline = "top";
      ctx.fillText(c.label, x0 + 10, y0 + 6);
    }

    // Edges
    for (let i = 0; i < this.edgeCount; i += 1) {
      const st = edgeState ? edgeState[i] | 0 : 0;
      if ((st & 1) !== 0) continue;
      const s = this.data.edges.src[i];
      const d = this.data.edges.dst[i];
      const sx = (this.prevPos[s * 2] + (this.currPos[s * 2] - this.prevPos[s * 2]) * morph) * zoom + panX + w * 0.5;
      const sy = (this.prevPos[s * 2 + 1] + (this.currPos[s * 2 + 1] - this.prevPos[s * 2 + 1]) * morph) * zoom + panY + h * 0.5;
      const dx = (this.prevPos[d * 2] + (this.currPos[d * 2] - this.prevPos[d * 2]) * morph) * zoom + panX + w * 0.5;
      const dy = (this.prevPos[d * 2 + 1] + (this.currPos[d * 2 + 1] - this.prevPos[d * 2 + 1]) * morph) * zoom + panY + h * 0.5;
      if (Math.max(sx, dx) < -20 || Math.min(sx, dx) > w + 20 || Math.max(sy, dy) < -20 || Math.min(sy, dy) > h + 20) continue;

      const dim = (st & 2) !== 0;
      const hi = (st & 4) !== 0;
      const r = Math.round(this.edgeColors[i * 4] * 255);
      const g = Math.round(this.edgeColors[i * 4 + 1] * 255);
      const b = Math.round(this.edgeColors[i * 4 + 2] * 255);
      const a = this.edgeColors[i * 4 + 3] * (hi ? 0.96 : dim ? 0.08 : 0.62);
      const rawStyle = this.edgeStyles[i] | 0;
      const dashKind = rawStyle & 3;
      ctx.strokeStyle = `rgba(${r},${g},${b},${a.toFixed(3)})`;
      ctx.lineWidth = Math.max(0.8, this.edgeWidths[i] * (hi ? 1.7 : 0.9));
      ctx.setLineDash(dashKind === 1 ? [7, 5] : dashKind === 2 ? [2.2, 4] : []);
      ctx.beginPath();
      ctx.moveTo(sx, sy);
      ctx.lineTo(dx, dy);
      ctx.stroke();
    }
    ctx.setLineDash([]);

    // Nodes
    const zoomPow = Math.pow(zoom, 0.55);
    const labelCands = [];
    for (let i = 0; i < this.nodeCount; i += 1) {
      const st = nodeState ? nodeState[i] | 0 : 0;
      if ((st & 1) !== 0) continue;
      const wx = this.prevPos[i * 2] + (this.currPos[i * 2] - this.prevPos[i * 2]) * morph;
      const wy = this.prevPos[i * 2 + 1] + (this.currPos[i * 2 + 1] - this.prevPos[i * 2 + 1]) * morph;
      const sx = wx * zoom + panX + w * 0.5;
      const sy = wy * zoom + panY + h * 0.5;
      let rPx = Math.max(2.5, this.radii[i] * zoomPow);
      if (sx + rPx < -20 || sx - rPx > w + 20 || sy + rPx < -20 || sy - rPx > h + 20) continue;

      const dim = (st & 2) !== 0;
      const hov = i === hoveredIdx;
      const sel = i === selectedIdx;
      const halo = (st & 16) !== 0;
      if (sel || hov) rPx *= 1.15;

      const r = Math.round(this.colors[i * 4] * 255);
      const g = Math.round(this.colors[i * 4 + 1] * 255);
      const b = Math.round(this.colors[i * 4 + 2] * 255);
      const a = this.colors[i * 4 + 3] * (dim ? 0.16 : 1.0);

      if (sel || hov || halo) {
        ctx.fillStyle = sel ? theme.accentCss : halo ? theme.dangerCss : `rgba(${r},${g},${b},0.28)`;
        ctx.beginPath();
        ctx.arc(sx, sy, rPx + (sel ? 4 : 3), 0, Math.PI * 2);
        ctx.fill();
      }

      ctx.fillStyle = `rgba(${r},${g},${b},${a.toFixed(3)})`;
      ctx.strokeStyle = sel ? theme.accentSolid : halo ? theme.dangerSolid : theme.bgCss;
      ctx.lineWidth = sel ? 2 : 1.2;
      const sh = this.shapes[i] | 0;
      ctx.beginPath();
      if (sh === 1) {
        const bw = rPx * 1.8;
        const bh = rPx * 1.5;
        if (ctx.roundRect) ctx.roundRect(sx - bw * 0.5, sy - bh * 0.5, bw, bh, rPx * 0.35);
        else ctx.rect(sx - bw * 0.5, sy - bh * 0.5, bw, bh);
      } else if (sh === 2) {
        ctx.moveTo(sx, sy - rPx * 1.1);
        ctx.lineTo(sx + rPx * 1.1, sy);
        ctx.lineTo(sx, sy + rPx * 1.1);
        ctx.lineTo(sx - rPx * 1.1, sy);
        ctx.closePath();
      } else if (sh === 3) {
        for (let k = 0; k < 6; k += 1) {
          const ang = (Math.PI / 3) * k - Math.PI / 6;
          const px = sx + Math.cos(ang) * rPx * 1.05;
          const py = sy + Math.sin(ang) * rPx * 1.05;
          if (k === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py);
        }
        ctx.closePath();
      } else {
        ctx.arc(sx, sy, rPx, 0, Math.PI * 2);
      }
      ctx.fill();
      ctx.stroke();

      if (showLabels && (!dim || sel || hov)) {
        const imp = this.data.nodes.pagerank[i] / (this.data.stats.maxPr || 1);
        if (sel || hov || (this.nodeCount <= 90 && zoom >= 0.42) || zoom >= labelThreshold || imp >= 0.22) {
          labelCands.push({ i, sx, sy, rPx, score: sel || hov ? 999 : imp, isFocus: sel || hov });
        }
      }
    }

    if (!showLabels) return;
    labelCands.sort((a, b) => b.score - a.score);
    ctx.font = "500 11.5px Inter, system-ui, sans-serif";
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    const placed = [];
    for (let k = 0; k < Math.min(labelCands.length, 140); k += 1) {
      const c = labelCands[k];
      const raw = this.data.nodes.labels[c.i] || this.data.nodes.ids[c.i];
      const txt = raw.length > 26 && !c.isFocus ? `${raw.slice(0, 24)}…` : raw;
      let tw = this.widthCache.get(txt);
      if (tw === undefined) {
        tw = ctx.measureText(txt).width;
        if (this.widthCache.size < 4096) this.widthCache.set(txt, tw);
      }
      const x0 = c.sx - tw * 0.5 - 4;
      const x1 = c.sx + tw * 0.5 + 4;
      const y0 = c.sy + c.rPx + 4;
      const y1 = y0 + 14;
      if (!c.isFocus && placed.some((b) => x0 < b[2] && x1 > b[0] && y0 < b[3] && y1 > b[1])) continue;
      placed.push([x0, y0, x1, y1]);
      ctx.fillStyle = c.isFocus ? theme.labelBgFocus : theme.labelBg;
      ctx.beginPath();
      if (ctx.roundRect) ctx.roundRect(x0, y0, x1 - x0, y1 - y0, 4);
      else ctx.rect(x0, y0, x1 - x0, y1 - y0);
      ctx.fill();
      ctx.fillStyle = c.isFocus ? theme.labelFocus : theme.label;
      ctx.fillText(txt, c.sx, y0 + 1);
    }
  }

  dispose() {}
}
