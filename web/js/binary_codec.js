//! Zero-copy `KGB1` binary topology codec matching `rust/knowgraph-core/src/binary.rs`.

export const KGB1_MAGIC = "KGB1";
export const KGB1_VERSION = 1;
export const FLAG_HAS_CLUSTERS = 1;

// Node flag bits
export const NF_STATUS_MASK = 0b11;
export const NF_CONFLICT = 1 << 2;
export const NF_ARTICULATION = 1 << 3;
export const NF_AUDIT_SHIFT = 4;
export const NF_HAS_XREF = 1 << 6;

// Edge flag bits
export const EF_DIRECTED = 1 << 0;
export const EF_REFUTED = 1 << 1;
export const EF_STATUS_SHIFT = 2;
export const EF_CONFLICT = 1 << 4;
export const EF_BRIDGE = 1 << 5;
export const EF_XREF_BRIDGE = 1 << 6;

const STATUS_NAMES = ["active", "disputed", "retracted", "superseded"];
const AUDIT_NAMES = ["none", "alive", "dead", "uncertain"];
const textDecoder = new TextDecoder("utf-8");

export function statusNameFromFlags(flags) {
  return STATUS_NAMES[flags & NF_STATUS_MASK] || "active";
}

export function edgeStatusNameFromFlags(flags) {
  return STATUS_NAMES[(flags >> EF_STATUS_SHIFT) & 0b11] || "active";
}

export function auditNameFromFlags(flags) {
  return AUDIT_NAMES[(flags >> NF_AUDIT_SHIFT) & 0b11] || "none";
}

function align4(offset) {
  const rem = offset & 3;
  return rem === 0 ? offset : offset + (4 - rem);
}

/**
 * Decode a `KGB1` little-endian `ArrayBuffer` (or `Uint8Array`) into typed-array SoA views.
 * Zero copy when the backing buffer is 4-byte aligned.
 */
export function decodeKgb1(input) {
  let buf;
  if (input instanceof ArrayBuffer) {
    buf = input;
  } else if (ArrayBuffer.isView(input)) {
    if (input.byteOffset === 0 && input.byteLength === input.buffer.byteLength) {
      buf = input.buffer;
    } else if ((input.byteOffset & 3) === 0) {
      buf = input.buffer;
      // Handle non-zero aligned slice below via offset
    } else {
      buf = input.slice().buffer;
    }
  } else {
    throw new Error("KGB1 decoder expects an ArrayBuffer or TypedArray.");
  }

  const baseOffset =
    ArrayBuffer.isView(input) && input.buffer === buf ? input.byteOffset : 0;
  const totalLen = ArrayBuffer.isView(input) ? input.byteLength : buf.byteLength;
  if (totalLen < 32) {
    throw new Error(`Invalid KGB1 buffer: too short (${totalLen} bytes).`);
  }

  const view = new DataView(buf, baseOffset, totalLen);
  const magic = String.fromCharCode(
    view.getUint8(0),
    view.getUint8(1),
    view.getUint8(2),
    view.getUint8(3),
  );
  if (magic !== KGB1_MAGIC) {
    throw new Error(`Invalid KGB1 magic header: ${magic}`);
  }
  const version = view.getUint32(4, true);
  if (version !== KGB1_VERSION) {
    throw new Error(`Unsupported KGB1 version: ${version}`);
  }

  const nodeCount = view.getUint32(8, true);
  const edgeCount = view.getUint32(12, true);
  const typeCount = view.getUint32(16, true);
  const relCount = view.getUint32(20, true);
  const communityCount = view.getUint32(24, true);
  const headerFlags = view.getUint32(28, true);

  let off = 32;
  const takeF32 = (n) => {
    const arr = new Float32Array(buf, baseOffset + off, n);
    off += n * 4;
    return arr;
  };
  const takeU32 = (n) => {
    const arr = new Uint32Array(buf, baseOffset + off, n);
    off += n * 4;
    return arr;
  };
  const takeU16 = (n) => {
    const arr = new Uint16Array(buf, baseOffset + off, n);
    off = align4(off + n * 2);
    return arr;
  };

  // Node SoA
  const x = takeF32(nodeCount);
  const y = takeF32(nodeCount);
  const pagerank = takeF32(nodeCount);
  const betweenness = takeF32(nodeCount);
  const confidence = takeF32(nodeCount);
  const degree = takeU32(nodeCount);
  const typeIdx = takeU16(nodeCount);
  const communityIdx = takeU16(nodeCount);
  const nodeFlags = takeU16(nodeCount);

  // Edge SoA
  const srcIdx = takeU32(edgeCount);
  const dstIdx = takeU32(edgeCount);
  const relIdx = takeU16(edgeCount);
  const edgeFlags = takeU16(edgeCount);
  const edgeConfidence = takeF32(edgeCount);

  const bytes = new Uint8Array(buf, baseOffset, totalLen);
  const readStrings = (count) => {
    const list = new Array(count);
    for (let i = 0; i < count; i += 1) {
      const len = view.getUint32(off, true);
      off += 4;
      list[i] = textDecoder.decode(bytes.subarray(off, off + len));
      off += len;
    }
    return list;
  };

  const typeNames = readStrings(typeCount);
  const relNames = readStrings(relCount);
  const nodeIds = readStrings(nodeCount);
  const nodeLabels = readStrings(nodeCount);
  const edgeIds = readStrings(edgeCount);

  const clusters = [];
  if ((headerFlags & FLAG_HAS_CLUSTERS) !== 0 && off < totalLen) {
    off = align4(off);
    if (off + 4 <= totalLen) {
      const clusterCount = view.getUint32(off, true);
      off += 4;
      for (let i = 0; i < clusterCount; i += 1) {
        const minX = view.getFloat32(off, true); off += 4;
        const minY = view.getFloat32(off, true); off += 4;
        const maxX = view.getFloat32(off, true); off += 4;
        const maxY = view.getFloat32(off, true); off += 4;
        const idLen = view.getUint32(off, true); off += 4;
        const id = textDecoder.decode(bytes.subarray(off, off + idLen)); off += idLen;
        const lblLen = view.getUint32(off, true); off += 4;
        const label = textDecoder.decode(bytes.subarray(off, off + lblLen)); off += lblLen;
        clusters.push({ id, label, minX, minY, maxX, maxY });
      }
    }
  }

  let minX = Infinity;
  let maxX = -Infinity;
  let minY = Infinity;
  let maxY = -Infinity;
  let maxPr = 0;
  let maxBw = 0;
  let maxDeg = 1;
  const nodeIndexById = new Map();
  for (let i = 0; i < nodeCount; i += 1) {
    const px = x[i];
    const py = y[i];
    if (px < minX) minX = px;
    if (px > maxX) maxX = px;
    if (py < minY) minY = py;
    if (py > maxY) maxY = py;
    if (pagerank[i] > maxPr) maxPr = pagerank[i];
    if (betweenness[i] > maxBw) maxBw = betweenness[i];
    if (degree[i] > maxDeg) maxDeg = degree[i];
    nodeIndexById.set(nodeIds[i], i);
  }
  const edgeIndexById = new Map();
  for (let i = 0; i < edgeCount; i += 1) {
    edgeIndexById.set(edgeIds[i], i);
  }
  if (!Number.isFinite(minX)) {
    minX = -100; maxX = 100; minY = -100; maxY = 100;
  }

  return {
    version,
    nodeCount,
    edgeCount,
    communityCount,
    typeNames,
    relNames,
    nodes: {
      x,
      y,
      pagerank,
      betweenness,
      confidence,
      degree,
      typeIdx,
      communityIdx,
      flags: nodeFlags,
      ids: nodeIds,
      labels: nodeLabels,
      indexById: nodeIndexById,
    },
    edges: {
      src: srcIdx,
      dst: dstIdx,
      relIdx,
      flags: edgeFlags,
      confidence: edgeConfidence,
      ids: edgeIds,
      indexById: edgeIndexById,
    },
    clusters,
    bounds: { minX, maxX, minY, maxY },
    stats: { maxPr: maxPr || 1, maxBw: maxBw || 1, maxDeg },
  };
}
