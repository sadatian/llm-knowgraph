/**
 * Multi-Source Data Loader Modal (<dialog id="sources-dialog">).
 * Wires Server, Google Drive, Local Directory (FSA + webkitdirectory),
 * ZIP Archive, Direct JSONL/JSON File Upload (with Drag & Drop), and
 * GitHub Repository (public or private PAT in memory only) loaders.
 *
 * Hard invariants:
 * - Zero innerHTML / outerHTML / insertAdjacentHTML.
 * - Zero CDN / external packages.
 * - Strictly read-only; NEVER persist GitHub PATs to localStorage.
 */

import { extractZipTextFiles } from "./zip_reader.js";
import { createLocalModeProviderFromFileMap } from "./local_fs_adapter.js";
import { loadClientState, saveClientState } from "./persistence.js";

const ALLOWED_TEXT_EXTS = [".jsonl", ".json", ".md"];

function hasAllowedExtension(name, exts = ALLOWED_TEXT_EXTS) {
  const lower = String(name || "").toLowerCase();
  return exts.some((ext) => lower.endsWith(ext));
}

function setStatusBanner(message = "", kind = "info") {
  const banner = document.getElementById("sources-status-banner");
  if (!banner) return;
  if (!message) {
    banner.className = "gdrive-banner hidden";
    banner.textContent = "";
    return;
  }
  banner.className = `gdrive-banner gdrive-banner-${kind}`;
  banner.textContent = message;
}

function decodeBase64Utf8(b64) {
  const cleaned = String(b64 || "").replace(/\s+/g, "");
  const binStr = atob(cleaned);
  const bytes = new Uint8Array(binStr.length);
  for (let i = 0; i < binStr.length; i += 1) {
    bytes[i] = binStr.charCodeAt(i);
  }
  return new TextDecoder("utf-8").decode(bytes);
}

function parseGithubRepoInput(raw) {
  const trimmed = String(raw || "").trim();
  if (!trimmed) return null;
  // Accept either `owner/repo` or `https://github.com/owner/repo(.git)?`
  const urlMatch = trimmed.match(
    /^https?:\/\/github\.com\/([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+?)(?:\.git)?(?:\/.*)?$/i
  );
  if (urlMatch) {
    return { owner: urlMatch[1], repo: urlMatch[2] };
  }
  const slugMatch = trimmed.match(/^([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+)$/);
  if (slugMatch) {
    return { owner: slugMatch[1], repo: slugMatch[2] };
  }
  return null;
}

async function readFileListToMap(fileList, { exts = ALLOWED_TEXT_EXTS } = {}) {
  const files = Array.from(fileList || []);
  const fileMap = {};
  for (const file of files) {
    const relPath = String(file.webkitRelativePath || file.name || "")
      .replace(/\\/g, "/")
      .replace(/^\/+/, "");
    if (!relPath || !hasAllowedExtension(relPath, exts)) continue;
    fileMap[relPath] = await file.text();
  }
  return fileMap;
}

async function fetchGithubFileMap({ owner, repo, branch, subpath, token }) {
  const headers = { Accept: "application/vnd.github+json" };
  if (token) {
    headers.Authorization = `Bearer ${token}`;
  }

  const treeUrl = `https://api.github.com/repos/${encodeURIComponent(owner)}/${encodeURIComponent(
    repo
  )}/git/trees/${encodeURIComponent(branch)}?recursive=1`;
  const treeRes = await fetch(treeUrl, { headers });
  if (!treeRes.ok) {
    if (treeRes.status === 404) {
      throw new Error(
        `GitHub repository or branch not found (${owner}/${repo}@${branch}). If private, provide a PAT.`
      );
    }
    if (treeRes.status === 403 || treeRes.status === 429) {
      throw new Error("GitHub API rate limit exceeded. Provide a personal access token or retry later.");
    }
    throw new Error(`GitHub tree request failed (HTTP ${treeRes.status}).`);
  }

  const treeJson = await treeRes.json();
  const entries = Array.isArray(treeJson?.tree) ? treeJson.tree : [];

  const cleanSubpath = String(subpath || "")
    .trim()
    .replace(/\\/g, "/")
    .replace(/^\/+|\/+$/g, "");
  const prefix = cleanSubpath ? `${cleanSubpath}/` : "";

  const matchingBlobs = entries.filter((item) => {
    if (!item || item.type !== "blob" || typeof item.path !== "string") return false;
    if (prefix && !item.path.startsWith(prefix)) return false;
    return hasAllowedExtension(item.path, [".jsonl", ".json"]);
  });

  if (matchingBlobs.length === 0) {
    const where = cleanSubpath ? ` under "${cleanSubpath}"` : "";
    throw new Error(`No .jsonl or .json files found in ${owner}/${repo}@${branch}${where}.`);
  }

  const fileMap = {};
  const concurrency = 6;
  let cursor = 0;

  async function worker() {
    while (cursor < matchingBlobs.length) {
      const idx = cursor;
      cursor += 1;
      const blob = matchingBlobs[idx];
      const relPath = prefix ? blob.path.slice(prefix.length) : blob.path;

      if (token) {
        const blobUrl = `https://api.github.com/repos/${encodeURIComponent(
          owner
        )}/${encodeURIComponent(repo)}/git/blobs/${encodeURIComponent(blob.sha)}`;
        const res = await fetch(blobUrl, { headers });
        if (!res.ok) {
          throw new Error(`Failed to fetch ${blob.path} from GitHub API (HTTP ${res.status}).`);
        }
        const data = await res.json();
        fileMap[relPath] =
          data.encoding === "base64" ? decodeBase64Utf8(data.content) : String(data.content ?? "");
      } else {
        const encodedPath = blob.path
          .split("/")
          .map((seg) => encodeURIComponent(seg))
          .join("/");
        const rawUrl = `https://raw.githubusercontent.com/${encodeURIComponent(
          owner
        )}/${encodeURIComponent(repo)}/${encodeURIComponent(branch)}/${encodedPath}`;
        const res = await fetch(rawUrl);
        if (!res.ok) {
          throw new Error(`Failed to fetch ${blob.path} from raw.githubusercontent.com (HTTP ${res.status}).`);
        }
        fileMap[relPath] = await res.text();
      }
    }
  }

  const workers = Array.from({ length: Math.min(concurrency, matchingBlobs.length) }, () => worker());
  await Promise.all(workers);

  return fileMap;
}

/**
 * Initializes the multi-source `<dialog id="sources-dialog">` and wires all 6 source panels.
 *
 * @param {{
 *   onActivateProvider?: (provider: object, meta: { sourceType: string, label: string }) => Promise<void>|void,
 *   onSwitchServer?: () => Promise<void>|void,
 *   onOpenGDrive?: () => Promise<void>|void,
 *   onOpenLocalDirPicker?: () => Promise<void>|void,
 * }} handlers
 */
export function openSourcesModal() {
  const dialog = document.getElementById("sources-dialog");
  if (!dialog) return;
  setStatusBanner("", "info");
  if (!dialog.open && typeof dialog.showModal === "function") {
    dialog.showModal();
  }
}

export function initSourcesModal({
  onActivateProvider,
  onSwitchServer,
  onOpenGDrive,
  onOpenLocalDirPicker,
} = {}) {
  const dialog = document.getElementById("sources-dialog");
  if (!dialog) return;

  const openBtn = document.getElementById("btn-open-sources");
  const closeBtn = document.getElementById("sources-close-btn");

  const closeDialog = () => {
    if (dialog.open) dialog.close();
  };

  const openDialog = () => {
    setStatusBanner("", "info");
    if (!dialog.open) dialog.showModal();
  };

  if (openBtn) {
    openBtn.addEventListener("click", openDialog);
  }
  if (closeBtn) {
    closeBtn.addEventListener("click", closeDialog);
  }

  // Light-dismiss backdrop click fallback for browsers without native `closedby="any"`.
  dialog.addEventListener("click", (ev) => {
    if (ev.target === dialog) {
      closeDialog();
    }
  });

  // 1. Server Workspace
  const btnServer = document.getElementById("src-btn-server");
  if (btnServer) {
    btnServer.addEventListener("click", async () => {
      closeDialog();
      if (typeof onSwitchServer === "function") {
        await onSwitchServer();
      }
    });
  }

  // 2. Google Drive
  const btnGDrive = document.getElementById("src-btn-gdrive");
  if (btnGDrive) {
    btnGDrive.addEventListener("click", async () => {
      closeDialog();
      if (typeof onOpenGDrive === "function") {
        await onOpenGDrive();
      }
    });
  }

  // 3. Local Directory Picker (File System Access API)
  const btnLocalDir = document.getElementById("src-btn-local-dir");
  if (btnLocalDir) {
    btnLocalDir.addEventListener("click", async () => {
      closeDialog();
      if (typeof onOpenLocalDirPicker === "function") {
        await onOpenLocalDirPicker();
      }
    });
  }

  // Shared helper to compile a fileMap and activate the provider
  async function compileAndActivate(fileMap, sourceType, label) {
    const count = Object.keys(fileMap).length;
    if (count === 0) {
      setStatusBanner("No .jsonl, .json, or .md knowledge-graph files were found.", "error");
      return;
    }
    setStatusBanner(`Compiling ${count} file(s) with WASM...`, "info");
    const provider = await createLocalModeProviderFromFileMap(fileMap, label);
    setStatusBanner(`Loaded ${label} (${provider.slugCount} graph(s)).`, "ok");
    if (typeof onActivateProvider === "function") {
      await onActivateProvider(provider, { sourceType, label });
    }
    closeDialog();
  }

  // 4. Fallback Local Folder (<input type="file" webkitdirectory multiple>)
  const inputWebkitDir = document.getElementById("src-input-webkitdir");
  if (inputWebkitDir) {
    inputWebkitDir.addEventListener("change", async () => {
      try {
        const files = inputWebkitDir.files;
        if (!files || files.length === 0) return;
        setStatusBanner("Reading local folder files...", "info");
        const fileMap = await readFileListToMap(files, { exts: ALLOWED_TEXT_EXTS });
        const label = "Local Folder (WASM)";
        await compileAndActivate(fileMap, "local-files", label);
      } catch (err) {
        setStatusBanner(err?.message || "Failed to load local folder.", "error");
      } finally {
        inputWebkitDir.value = "";
      }
    });
  }

  // Helper to load a single .zip File
  async function handleZipFile(file) {
    setStatusBanner(`Extracting ${file.name}...`, "info");
    const buf = await file.arrayBuffer();
    const fileMap = await extractZipTextFiles(buf, { allowedExtensions: ALLOWED_TEXT_EXTS });
    const label = `ZIP: ${file.name}`;
    await compileAndActivate(fileMap, "zip", label);
  }

  // 5. ZIP Archive (<input type="file" accept=".zip">)
  const inputZip = document.getElementById("src-input-zip");
  if (inputZip) {
    inputZip.addEventListener("change", async () => {
      try {
        const file = inputZip.files?.[0];
        if (!file) return;
        await handleZipFile(file);
      } catch (err) {
        setStatusBanner(err?.message || "Failed to extract ZIP archive.", "error");
      } finally {
        inputZip.value = "";
      }
    });
  }

  // 6. Direct .jsonl / .json Files (<input type="file" multiple accept=".jsonl,.json">)
  const inputFiles = document.getElementById("src-input-files");
  if (inputFiles) {
    inputFiles.addEventListener("change", async () => {
      try {
        const files = inputFiles.files;
        if (!files || files.length === 0) return;
        setStatusBanner(`Reading ${files.length} file(s)...`, "info");
        const fileMap = await readFileListToMap(files, { exts: [".jsonl", ".json"] });
        const label =
          files.length === 1 ? `File: ${files[0].name}` : `Uploaded Files (${files.length})`;
        await compileAndActivate(fileMap, "local-files", label);
      } catch (err) {
        setStatusBanner(err?.message || "Failed to load uploaded files.", "error");
      } finally {
        inputFiles.value = "";
      }
    });
  }

  // Drag & Drop zone (#src-drop-zone) supporting both .zip and .jsonl/.json files
  const dropZone = document.getElementById("src-drop-zone");
  if (dropZone) {
    const setDragActive = (active) => {
      dropZone.classList.toggle("drag-over", active);
    };

    dropZone.addEventListener("dragover", (ev) => {
      ev.preventDefault();
      setDragActive(true);
    });
    dropZone.addEventListener("dragleave", () => {
      setDragActive(false);
    });
    dropZone.addEventListener("drop", async (ev) => {
      ev.preventDefault();
      setDragActive(false);
      try {
        const files = Array.from(ev.dataTransfer?.files || []);
        if (files.length === 0) return;
        const zipFile = files.find((f) => f.name.toLowerCase().endsWith(".zip"));
        if (zipFile) {
          await handleZipFile(zipFile);
          return;
        }
        setStatusBanner(`Reading ${files.length} dropped file(s)...`, "info");
        const fileMap = await readFileListToMap(files, { exts: [".jsonl", ".json"] });
        const label =
          files.length === 1 ? `File: ${files[0].name}` : `Dropped Files (${files.length})`;
        await compileAndActivate(fileMap, "local-files", label);
      } catch (err) {
        setStatusBanner(err?.message || "Failed to load dropped file(s).", "error");
      }
    });
  }

  // 7. GitHub Repository Form (#src-github-form)
  const ghForm = document.getElementById("src-github-form");
  const ghRepoInput = document.getElementById("src-gh-repo");
  const ghBranchInput = document.getElementById("src-gh-branch");
  const ghPathInput = document.getElementById("src-gh-path");
  const ghTokenInput = document.getElementById("src-gh-token");
  const ghLoadBtn = document.getElementById("src-btn-gh-load");

  // Pre-fill non-secret GitHub fields from localStorage (NEVER read/write PAT)
  const saved = loadClientState();
  if (ghRepoInput && saved.lastGithubRepo && !ghRepoInput.value) {
    ghRepoInput.value = String(saved.lastGithubRepo);
  }
  if (ghBranchInput && saved.lastGithubBranch && !ghBranchInput.value) {
    ghBranchInput.value = String(saved.lastGithubBranch);
  }
  if (ghPathInput && saved.lastGithubPath && !ghPathInput.value) {
    ghPathInput.value = String(saved.lastGithubPath);
  }

  if (ghForm) {
    ghForm.addEventListener("submit", async (ev) => {
      ev.preventDefault();
      const repoRaw = ghRepoInput?.value || "";
      const parsed = parseGithubRepoInput(repoRaw);
      if (!parsed) {
        setStatusBanner('Enter a valid GitHub repository as "owner/repo".', "error");
        return;
      }

      const branch = String(ghBranchInput?.value || "main").trim() || "main";
      const subpath = String(ghPathInput?.value || "").trim();
      const token = String(ghTokenInput?.value || "").trim();

      if (ghLoadBtn) ghLoadBtn.disabled = true;
      try {
        setStatusBanner(`Fetching tree for ${parsed.owner}/${parsed.repo}@${branch}...`, "info");
        const fileMap = await fetchGithubFileMap({
          owner: parsed.owner,
          repo: parsed.repo,
          branch,
          subpath,
          token,
        });

        // Persist only non-secret GitHub coordinates (never persist token).
        saveClientState({
          lastGithubRepo: `${parsed.owner}/${parsed.repo}`,
          lastGithubBranch: branch,
          lastGithubPath: subpath,
        });

        const label = `GitHub: ${parsed.owner}/${parsed.repo}`;
        await compileAndActivate(fileMap, "github", label);
      } catch (err) {
        setStatusBanner(err?.message || "Failed to load GitHub repository.", "error");
      } finally {
        if (ghLoadBtn) ghLoadBtn.disabled = false;
      }
    });
  }
}
