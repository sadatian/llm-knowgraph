//! Multi-Source Data Loader (<dialog id="sources-dialog">).
//! Wires Server, Google Drive, Read-Only Local Folder (FSAPI + webkitdirectory),
//! ZIP Archive, Direct JSONL/JSON Upload + Drag & Drop, and GitHub Repo (PAT in memory only).

import { createWorkerTransport } from "./client.js";
import { pickLocalDirectory, readDirectoryHandleFiles, supportsDirectoryPicker } from "./local_fs.js";
import { loadClientState, saveClientState, saveLocalDirHandle } from "./persistence.js";
import { extractZipTextFiles, normalizeFileMap } from "./zip_reader.js";

const ALLOWED_TEXT_EXTS = [".jsonl", ".json", ".md"];

function hasAllowedExtension(name, exts = ALLOWED_TEXT_EXTS) {
  const lower = String(name || "").toLowerCase();
  return exts.some((ext) => lower.endsWith(ext));
}

function setStatusBanner(message = "", kind = "info") {
  const banner = document.getElementById("sources-status-banner");
  if (!banner) return;
  if (!message) {
    banner.className = "banner hidden";
    banner.textContent = "";
    return;
  }
  banner.className = `banner banner-${kind}`;
  banner.textContent = message;
}

function decodeBase64Utf8(b64) {
  const binStr = atob(String(b64 || "").replace(/\s+/g, ""));
  const bytes = new Uint8Array(binStr.length);
  for (let i = 0; i < binStr.length; i += 1) bytes[i] = binStr.charCodeAt(i);
  return new TextDecoder("utf-8").decode(bytes);
}

function parseGithubRepoInput(raw) {
  const trimmed = String(raw || "").trim();
  const urlMatch = trimmed.match(/^https?:\/\/github\.com\/([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+?)(?:\.git)?(?:\/.*)?$/i);
  if (urlMatch) return { owner: urlMatch[1], repo: urlMatch[2] };
  const slugMatch = trimmed.match(/^([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+)$/);
  if (slugMatch) return { owner: slugMatch[1], repo: slugMatch[2] };
  return null;
}

async function readFileListToMap(fileList, exts = ALLOWED_TEXT_EXTS) {
  const map = {};
  for (const file of Array.from(fileList || [])) {
    const relPath = String(file.webkitRelativePath || file.name || "").replace(/\\/g, "/").replace(/^\/+/, "");
    if (!relPath || !hasAllowedExtension(relPath, exts)) continue;
    map[relPath] = await file.text();
  }
  return map;
}

async function fetchGithubFileMap({ owner, repo, branch, subpath, token }) {
  const headers = { Accept: "application/vnd.github+json" };
  if (token) headers.Authorization = `Bearer ${token}`;

  const treeUrl = `https://api.github.com/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/git/trees/${encodeURIComponent(branch)}?recursive=1`;
  const treeRes = await fetch(treeUrl, { headers });
  if (!treeRes.ok) {
    if (treeRes.status === 404) throw new Error(`Repository or branch not found (${owner}/${repo}@${branch}).`);
    if (treeRes.status === 403 || treeRes.status === 429) throw new Error("GitHub API rate limit exceeded. Provide a PAT or retry later.");
    throw new Error(`GitHub tree request failed (HTTP ${treeRes.status}).`);
  }
  const treeJson = await treeRes.json();
  const cleanSub = String(subpath || "").trim().replace(/\\/g, "/").replace(/^\/+|\/+$/g, "");
  const prefix = cleanSub ? `${cleanSub}/` : "";
  const blobs = (treeJson?.tree || []).filter((item) =>
    item?.type === "blob" &&
    typeof item.path === "string" &&
    (!prefix || item.path.startsWith(prefix)) &&
    hasAllowedExtension(item.path, [".jsonl", ".json"]),
  );
  if (!blobs.length) throw new Error(`No .jsonl/.json files found in ${owner}/${repo}@${branch}${cleanSub ? `/${cleanSub}` : ""}.`);

  const fileMap = {};
  let cursor = 0;
  const worker = async () => {
    while (cursor < blobs.length) {
      const blob = blobs[cursor++];
      const rel = prefix ? blob.path.slice(prefix.length) : blob.path;
      if (token) {
        const blobUrl = `https://api.github.com/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/git/blobs/${encodeURIComponent(blob.sha)}`;
        const r = await fetch(blobUrl, { headers });
        if (!r.ok) throw new Error(`GitHub blob fetch failed (${blob.path}, HTTP ${r.status}).`);
        const d = await r.json();
        fileMap[rel] = d.encoding === "base64" ? decodeBase64Utf8(d.content) : String(d.content ?? "");
      } else {
        const encPath = blob.path.split("/").map(encodeURIComponent).join("/");
        const r = await fetch(`https://raw.githubusercontent.com/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/${encodeURIComponent(branch)}/${encPath}`);
        if (!r.ok) throw new Error(`Failed fetching ${blob.path} (HTTP ${r.status}).`);
        fileMap[rel] = await r.text();
      }
    }
  };
  await Promise.all(Array.from({ length: Math.min(6, blobs.length) }, worker));
  return fileMap;
}

export function openSourcesModal() {
  const dlg = document.getElementById("sources-dialog");
  if (!dlg) return;
  setStatusBanner("");
  if (!dlg.open) dlg.showModal();
}

export function initSourcesModal({ onActivateTransport, onSwitchServer, onOpenGDrive } = {}) {
  const dlg = document.getElementById("sources-dialog");
  if (!dlg) return;

  const close = () => { if (dlg.open) dlg.close(); };
  document.getElementById("btn-open-sources")?.addEventListener("click", openSourcesModal);
  document.getElementById("btn-empty-sources")?.addEventListener("click", openSourcesModal);
  document.getElementById("sources-close-btn")?.addEventListener("click", close);

  document.getElementById("src-btn-server")?.addEventListener("click", async () => {
    close();
    if (onSwitchServer) await onSwitchServer();
  });

  document.getElementById("src-btn-gdrive")?.addEventListener("click", async () => {
    close();
    if (onOpenGDrive) await onOpenGDrive();
  });

  async function compileFiles(files, label, reloadFn = null) {
    if (!files.length) {
      setStatusBanner("No .jsonl, .json, or .md files found.", "error");
      return;
    }
    setStatusBanner(`Compiling ${files.length} file(s) in WASM Worker...`, "info");
    const transport = await createWorkerTransport(files, { label, reloadFn });
    setStatusBanner(`Loaded ${label} (${transport.graphCount} graph(s)).`, "ok");
    if (onActivateTransport) await onActivateTransport(transport);
    close();
  }

  document.getElementById("src-btn-local-dir")?.addEventListener("click", async () => {
    try {
      if (!supportsDirectoryPicker()) {
        setStatusBanner("Directory Picker unavailable in this browser — use Browse Dir or ZIP.", "warn");
        return;
      }
      const handle = await pickLocalDirectory();
      await saveLocalDirHandle(handle);
      const files = await readDirectoryHandleFiles(handle);
      await compileFiles(files, `Local: ${handle.name}`, () => readDirectoryHandleFiles(handle));
    } catch (err) {
      if (err?.name !== "AbortError") {
        setStatusBanner(err?.message || "Failed opening folder.", "error");
      }
    }
  });

  document.getElementById("src-input-webkitdir")?.addEventListener("change", async (ev) => {
    const input = ev.target;
    try {
      const files = input.files;
      if (!files?.length) return;
      const map = await readFileListToMap(files, ALLOWED_TEXT_EXTS);
      await compileFiles(normalizeFileMap(map), "Local Folder (WASM)", () => Promise.resolve(normalizeFileMap(map)));
    } catch (err) {
      setStatusBanner(err?.message || "Failed loading folder.", "error");
    } finally {
      input.value = "";
    }
  });

  async function handleZip(file) {
    setStatusBanner(`Extracting ${file.name}...`, "info");
    const map = await extractZipTextFiles(await file.arrayBuffer(), { allowedExtensions: ALLOWED_TEXT_EXTS });
    const normalized = normalizeFileMap(map);
    await compileFiles(normalized, `ZIP: ${file.name}`, () => Promise.resolve(normalized));
  }

  document.getElementById("src-input-zip")?.addEventListener("change", async (ev) => {
    const input = ev.target;
    try {
      const file = input.files?.[0];
      if (file) await handleZip(file);
    } catch (err) {
      setStatusBanner(err?.message || "Failed extracting ZIP.", "error");
    } finally {
      input.value = "";
    }
  });

  document.getElementById("src-input-files")?.addEventListener("change", async (ev) => {
    const input = ev.target;
    try {
      if (!input.files?.length) return;
      const map = await readFileListToMap(input.files, [".jsonl", ".json"]);
      const label = input.files.length === 1 ? `File: ${input.files[0].name}` : `Files (${input.files.length})`;
      const normalized = normalizeFileMap(map);
      await compileFiles(normalized, label, () => Promise.resolve(normalized));
    } catch (err) {
      setStatusBanner(err?.message || "Failed loading files.", "error");
    } finally {
      input.value = "";
    }
  });

  const dropZone = document.getElementById("src-drop-zone");
  if (dropZone) {
    dropZone.addEventListener("dragover", (e) => { e.preventDefault(); dropZone.classList.add("drag-over"); });
    dropZone.addEventListener("dragleave", () => dropZone.classList.remove("drag-over"));
    dropZone.addEventListener("drop", async (e) => {
      e.preventDefault();
      dropZone.classList.remove("drag-over");
      try {
        const files = Array.from(e.dataTransfer?.files || []);
        if (!files.length) return;
        const zip = files.find((f) => f.name.toLowerCase().endsWith(".zip"));
        if (zip) { await handleZip(zip); return; }
        const map = await readFileListToMap(files, [".jsonl", ".json"]);
        const normalized = normalizeFileMap(map);
        await compileFiles(normalized, `Dropped (${files.length})`, () => Promise.resolve(normalized));
      } catch (err) {
        setStatusBanner(err?.message || "Failed reading dropped files.", "error");
      }
    });
  }

  const ghRepo = document.getElementById("src-gh-repo");
  const ghBranch = document.getElementById("src-gh-branch");
  const ghPath = document.getElementById("src-gh-path");
  const ghToken = document.getElementById("src-gh-token");
  const ghBtn = document.getElementById("src-btn-gh-load");

  const saved = loadClientState();
  if (ghRepo && saved.lastGithubRepo) ghRepo.value = saved.lastGithubRepo;
  if (ghBranch && saved.lastGithubBranch) ghBranch.value = saved.lastGithubBranch;
  if (ghPath && saved.lastGithubPath) ghPath.value = saved.lastGithubPath;

  document.getElementById("src-github-form")?.addEventListener("submit", async (e) => {
    e.preventDefault();
    const parsed = parseGithubRepoInput(ghRepo?.value || "");
    if (!parsed) {
      setStatusBanner('Enter a valid GitHub repository as "owner/repo".', "error");
      return;
    }
    const branch = String(ghBranch?.value || "main").trim() || "main";
    const subpath = String(ghPath?.value || "").trim();
    const token = String(ghToken?.value || "").trim();
    if (ghBtn) ghBtn.disabled = true;
    try {
      const fetchFn = async () => normalizeFileMap(await fetchGithubFileMap({ owner: parsed.owner, repo: parsed.repo, branch, subpath, token }));
      setStatusBanner(`Fetching ${parsed.owner}/${parsed.repo}@${branch}...`, "info");
      const files = await fetchFn();
      saveClientState({
        lastGithubRepo: `${parsed.owner}/${parsed.repo}`,
        lastGithubBranch: branch,
        lastGithubPath: subpath,
      });
      await compileFiles(files, `GitHub: ${parsed.owner}/${parsed.repo}`, fetchFn);
    } catch (err) {
      setStatusBanner(err?.message || "GitHub load failed.", "error");
    } finally {
      if (ghBtn) ghBtn.disabled = false;
    }
  });
}
