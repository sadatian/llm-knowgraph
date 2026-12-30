//! Strictly read-only Browser Local Mode filesystem helper (`mode: "read"` ONLY).
//! Supports File System Access API (`showDirectoryPicker`), IndexedDB handle restore,
//! and fallback `<input type="file">` reading.

import { normalizePath } from "./zip_reader.js";

const ALLOWED_EXTS = [".jsonl", ".json", ".md"];
const KNOWN_SUBDIRS = new Set(["graphs", "deltas", "archive", "schema"]);

export function supportsDirectoryPicker() {
  return typeof window !== "undefined" && typeof window.showDirectoryPicker === "function";
}

function hasAllowedExt(name) {
  const lower = String(name || "").toLowerCase();
  return ALLOWED_EXTS.some((ext) => lower.endsWith(ext));
}

export async function ensureReadPermission(handle, { request = false } = {}) {
  if (!handle) return false;
  try {
    if (typeof handle.queryPermission === "function") {
      const perm = await handle.queryPermission({ mode: "read" });
      if (perm === "granted") return true;
    }
    if (request && typeof handle.requestPermission === "function") {
      const perm = await handle.requestPermission({ mode: "read" });
      return perm === "granted";
    }
  } catch {
    return false;
  }
  return false;
}

export async function pickLocalDirectory() {
  if (!supportsDirectoryPicker()) {
    throw new Error("File System Access API is not supported in this browser. Use folder/ZIP upload instead.");
  }
  return window.showDirectoryPicker({ mode: "read" });
}

/**
 * Recursively scan a read-only `FileSystemDirectoryHandle` into `{ relpath, content, size_bytes, mtime_ns }[]`.
 */
export async function readDirectoryHandleFiles(dirHandle) {
  const granted = await ensureReadPermission(dirHandle, { request: true });
  if (!granted) {
    throw new Error("Read permission was denied for the selected directory.");
  }

  const out = [];
  async function scanDir(handle, prefix, depth) {
    if (depth > 3) return;
    for await (const [name, entry] of handle.entries()) {
      if (!name || name === "." || name === ".." || name.startsWith(".")) continue;
      if (entry.kind === "directory") {
        if (depth === 0 && !KNOWN_SUBDIRS.has(name.toLowerCase())) continue;
        await scanDir(entry, prefix ? `${prefix}/${name}` : name, depth + 1);
      } else if (entry.kind === "file" && hasAllowedExt(name)) {
        const file = await entry.getFile();
        const relpath = normalizePath(prefix ? `${prefix}/${name}` : name);
        out.push({
          relpath,
          content: await file.text(),
          size_bytes: file.size,
          mtime_ns: Math.round((file.lastModified || 0) * 1_000_000),
        });
      }
    }
  }

  await scanDir(dirHandle, "", 0);
  out.sort((a, b) => a.relpath.localeCompare(b.relpath));
  return out;
}
