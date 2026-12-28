/**
 * Strict-CSP ES module wrapping the browser File System Access API
 * for read-only access to a local `knowledge-graphs/` directory.
 */

/**
 * Returns true if the current environment supports `window.showDirectoryPicker`.
 * @returns {boolean}
 */
export function isLocalFsSupported() {
  return (
    typeof window !== "undefined" &&
    typeof window.showDirectoryPicker === "function"
  );
}

/**
 * Prompts the user to select a local directory in read-only mode.
 * @returns {Promise<FileSystemDirectoryHandle>}
 */
export async function pickKnowledgeGraphsDirectory() {
  if (!isLocalFsSupported()) {
    throw new Error(
      "File System Access API (showDirectoryPicker) is not supported in this browser."
    );
  }
  return window.showDirectoryPicker({ mode: "read" });
}

/**
 * Resolves the `knowledge-graphs/` subdirectory when present on the handle,
 * otherwise returns the provided root handle directly.
 * @param {FileSystemDirectoryHandle} rootHandle
 * @returns {Promise<FileSystemDirectoryHandle>}
 */
export async function resolveKnowledgeGraphsHandle(rootHandle) {
  if (!rootHandle) {
    throw new TypeError("rootHandle is required.");
  }
  if (rootHandle.name === "knowledge-graphs") {
    return rootHandle;
  }
  try {
    return await rootHandle.getDirectoryHandle("knowledge-graphs", {
      create: false,
    });
  } catch {
    return rootHandle;
  }
}

/**
 * Recursively lists files in the given directory handle (read-only).
 * @param {FileSystemDirectoryHandle} dirHandle
 * @param {string} [prefix=""]
 * @returns {Promise<Array<{ path: string, name: string, handle: FileSystemFileHandle }>>}
 */
export async function listLocalFiles(dirHandle, prefix = "") {
  if (!dirHandle) {
    throw new TypeError("dirHandle is required.");
  }
  const results = [];
  for await (const [name, entry] of dirHandle.entries()) {
    const relativePath = prefix ? `${prefix}/${name}` : name;
    if (entry.kind === "file") {
      results.push({ path: relativePath, name, handle: entry });
    } else if (entry.kind === "directory") {
      const nested = await listLocalFiles(entry, relativePath);
      results.push(...nested);
    }
  }
  return results;
}

/**
 * Lists files inside the local `knowledge-graphs/` directory (read-only).
 * @param {FileSystemDirectoryHandle} rootHandle
 * @returns {Promise<Array<{ path: string, name: string, handle: FileSystemFileHandle }>>}
 */
export async function listKnowledgeGraphFiles(rootHandle) {
  const targetHandle = await resolveKnowledgeGraphsHandle(rootHandle);
  return listLocalFiles(targetHandle);
}

/**
 * Reads a file's UTF-8 text content from a `FileSystemFileHandle`.
 * @param {FileSystemFileHandle} fileHandle
 * @returns {Promise<string>}
 */
export async function readLocalFileText(fileHandle) {
  if (!fileHandle || typeof fileHandle.getFile !== "function") {
    throw new TypeError("Valid FileSystemFileHandle is required.");
  }
  const file = await fileHandle.getFile();
  return file.text();
}

/**
 * Reads a file by relative path from the given directory handle (read-only).
 * @param {FileSystemDirectoryHandle} rootHandle
 * @param {string} relativePath
 * @returns {Promise<string>}
 */
export async function readKnowledgeGraphFile(rootHandle, relativePath) {
  const targetHandle = await resolveKnowledgeGraphsHandle(rootHandle);
  const parts = String(relativePath || "")
    .split("/")
    .map((part) => part.trim())
    .filter(Boolean);

  if (parts.length === 0) {
    throw new TypeError("relativePath must be a non-empty path.");
  }

  let currentDir = targetHandle;
  for (let i = 0; i < parts.length - 1; i += 1) {
    currentDir = await currentDir.getDirectoryHandle(parts[i], {
      create: false,
    });
  }

  const fileHandle = await currentDir.getFileHandle(parts[parts.length - 1], {
    create: false,
  });
  return readLocalFileText(fileHandle);
}
