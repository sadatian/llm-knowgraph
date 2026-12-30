/**
 * Zero-dependency browser ZIP archive text extractor.
 * Supports STORE (method 0) and DEFLATE (method 8 via Web Streams DecompressionStream).
 * Strict-CSP compatible ES module (no CDN, no external packages).
 */

const EOCD_SIG = 0x06054b50;
const CD_SIG = 0x02014b50;
const LFH_SIG = 0x04034b50;

const WORKSPACE_ROOT_DIRS = new Set(["graphs", "deltas", "archive", "schema"]);

export function normalizePath(rawPath) {
  return String(rawPath || "")
    .replace(/\\/g, "/")
    .replace(/^\/+/, "")
    .replace(/^\.\//, "");
}

export function stripCommonLeadingPrefixes(entries) {
  if (entries.length === 0) return entries;
  let current = entries;
  // Iteratively strip a single common leading directory prefix (e.g. `repo-main/knowledge-graphs/`)
  // while preserving canonical KnowGraph root directories (`graphs/`, `deltas/`, `archive/`, `schema/`).
  for (let depth = 0; depth < 6; depth += 1) {
    const firstSlash = current[0].path.indexOf("/");
    if (firstSlash <= 0) break;
    const candidatePrefix = current[0].path.slice(0, firstSlash);
    if (WORKSPACE_ROOT_DIRS.has(candidatePrefix.toLowerCase())) break;
    const prefixWithSlash = `${candidatePrefix}/`;
    const allMatch = current.every(
      (item) => item.path.startsWith(prefixWithSlash) && item.path.length > prefixWithSlash.length
    );
    if (!allMatch) break;
    current = current.map((item) => ({
      path: item.path.slice(prefixWithSlash.length),
      text: item.text,
    }));
  }
  return current;
}

export function normalizeFileMap(fileMap) {
  const entries = Object.entries(fileMap || {})
    .map(([p, text]) => ({ path: normalizePath(p), text: String(text ?? "") }))
    .filter((item) => item.path && !item.path.split("/").includes(".."));
  const stripped = stripCommonLeadingPrefixes(entries);
  return stripped.map((item) => ({ relpath: item.path, content: item.text }));
}

/**
 * Extracts text files matching `allowedExtensions` from a ZIP archive `ArrayBuffer`.
 *
 * @param {ArrayBuffer|Uint8Array} arrayBuffer
 * @param {{ allowedExtensions?: string[] }} [options]
 * @returns {Promise<Record<string, string>>}
 */
export async function extractZipTextFiles(
  arrayBuffer,
  { allowedExtensions = [".jsonl", ".json", ".md"] } = {}
) {
  const bytes =
    arrayBuffer instanceof Uint8Array
      ? arrayBuffer
      : new Uint8Array(arrayBuffer instanceof ArrayBuffer ? arrayBuffer : new ArrayBuffer(0));

  if (bytes.byteLength < 22) {
    throw new Error("Invalid ZIP archive: file is too small.");
  }

  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);

  // Locate End of Central Directory (EOCD) scanning backwards (max comment length = 65535).
  const minOffset = Math.max(0, bytes.byteLength - 65557);
  let eocdOffset = -1;
  for (let i = bytes.byteLength - 22; i >= minOffset; i -= 1) {
    if (view.getUint32(i, true) === EOCD_SIG) {
      eocdOffset = i;
      break;
    }
  }
  if (eocdOffset < 0) {
    throw new Error("Invalid ZIP archive: End of Central Directory record not found.");
  }

  const cdEntryCount = view.getUint16(eocdOffset + 10, true);
  const cdSize = view.getUint32(eocdOffset + 12, true);
  const cdOffset = view.getUint32(eocdOffset + 16, true);

  if (cdOffset + cdSize > bytes.byteLength) {
    throw new Error("Invalid ZIP archive: Central Directory extends past end of file.");
  }

  const decoder = new TextDecoder("utf-8");
  const normalizedExts = (allowedExtensions || []).map((ext) => String(ext).toLowerCase());
  const extracted = [];

  let pos = cdOffset;
  for (let idx = 0; idx < cdEntryCount && pos + 46 <= bytes.byteLength; idx += 1) {
    if (view.getUint32(pos, true) !== CD_SIG) {
      throw new Error("Invalid ZIP archive: corrupt Central Directory entry.");
    }

    const compressionMethod = view.getUint16(pos + 10, true);
    const compressedSize = view.getUint32(pos + 20, true);
    const fileNameLen = view.getUint16(pos + 28, true);
    const extraLen = view.getUint16(pos + 30, true);
    const commentLen = view.getUint16(pos + 32, true);
    const localHeaderOffset = view.getUint32(pos + 42, true);

    const rawName = decoder.decode(bytes.subarray(pos + 46, pos + 46 + fileNameLen));
    pos += 46 + fileNameLen + extraLen + commentLen;

    const cleanName = normalizePath(rawName);
    if (!cleanName || cleanName.endsWith("/")) continue;
    if (cleanName.startsWith("__MACOSX/") || cleanName.includes("/__MACOSX/")) continue;
    if (cleanName.includes("..")) continue;

    const lowerName = cleanName.toLowerCase();
    if (
      normalizedExts.length > 0 &&
      !normalizedExts.some((ext) => lowerName.endsWith(ext))
    ) {
      continue;
    }

    if (localHeaderOffset + 30 > bytes.byteLength) continue;
    if (view.getUint32(localHeaderOffset, true) !== LFH_SIG) continue;

    const lfNameLen = view.getUint16(localHeaderOffset + 26, true);
    const lfExtraLen = view.getUint16(localHeaderOffset + 28, true);
    const dataStart = localHeaderOffset + 30 + lfNameLen + lfExtraLen;
    const dataEnd = dataStart + compressedSize;
    if (dataEnd > bytes.byteLength) continue;

    const compressed = bytes.subarray(dataStart, dataEnd);
    let text;
    if (compressionMethod === 0) {
      text = decoder.decode(compressed);
    } else if (compressionMethod === 8) {
      if (typeof DecompressionStream !== "function") {
        throw new Error(
          "This browser does not support DecompressionStream('deflate-raw') for ZIP decompression."
        );
      }
      const stream = new Blob([compressed])
        .stream()
        .pipeThrough(new DecompressionStream("deflate-raw"));
      text = await new Response(stream).text();
    } else {
      continue;
    }

    extracted.push({ path: cleanName, text });
  }

  const stripped = stripCommonLeadingPrefixes(extracted);
  const result = {};
  for (const item of stripped) {
    result[item.path] = item.text;
  }
  return result;
}
