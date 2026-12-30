//! Google Drive OAuth Login & Interactive Directory Picker (<dialog id="gdrive-dialog">).
//! Uses `ServerTransport` directly with zero inline styles and zero innerHTML.

import { setCsrfToken } from "./client.js";
import { loadClientState, saveClientState } from "./persistence.js";
import { el, replaceChildrenSafe } from "./safe_dom.js";

const pickerState = {
  serverClient: null,
  status: null,
  breadcrumbs: [{ id: "root", name: "My Drive" }],
  mode: "browse",
  searchQuery: "",
  folders: [],
  loading: false,
  onSourceChanged: null,
};

function getDialog() { return document.getElementById("gdrive-dialog"); }

function setBanner(message = "", kind = "info") {
  const banner = document.getElementById("gdrive-status-banner");
  if (!banner) return;
  if (!message) {
    banner.className = "banner hidden";
    banner.textContent = "";
    return;
  }
  banner.className = `banner banner-${kind}`;
  banner.textContent = message;
}

function renderBreadcrumbs() {
  const host = document.getElementById("gdrive-breadcrumbs");
  if (!host) return;
  if (pickerState.mode === "shared") {
    replaceChildrenSafe(host, el("span", { "aria-current": "location" }, "Shared with me"));
    return;
  }
  if (pickerState.mode === "search") {
    replaceChildrenSafe(host, el("span", { "aria-current": "location" }, `Search: "${pickerState.searchQuery}"`));
    return;
  }
  const nodes = [];
  pickerState.breadcrumbs.forEach((b, idx) => {
    const isLast = idx === pickerState.breadcrumbs.length - 1;
    if (isLast) {
      nodes.push(el("span", { "aria-current": "location" }, b.name));
    } else {
      nodes.push(
        el("button", {
          type: "button",
          class: "crumb-btn",
          onClick: () => {
            pickerState.breadcrumbs = pickerState.breadcrumbs.slice(0, idx + 1);
            pickerState.mode = "browse";
            loadFolders();
          },
        }, b.name),
        el("span", { "aria-hidden": "true" }, "/"),
      );
    }
  });
  replaceChildrenSafe(host, nodes);

  const useCurBtn = document.getElementById("gdrive-use-current-btn");
  if (useCurBtn) {
    const cur = pickerState.breadcrumbs[pickerState.breadcrumbs.length - 1];
    const hasFolder = Boolean(cur && cur.id !== "root");
    useCurBtn.disabled = !hasFolder;
    useCurBtn.textContent = hasFolder ? `Select "${cur.name}"` : "Select Current Folder";
  }
}

function renderFolderList() {
  const host = document.getElementById("gdrive-folder-list");
  if (!host) return;
  if (pickerState.loading) {
    replaceChildrenSafe(host, el("div", { class: "empty-state" }, "Loading Google Drive directories..."));
    return;
  }
  if (!pickerState.folders.length) {
    replaceChildrenSafe(host, el("div", { class: "empty-state" }, "No folders found in this location."));
    return;
  }

  const activeId = pickerState.status?.selected_folder?.id || null;
  replaceChildrenSafe(
    host,
    pickerState.folders.map((f) => {
      const isSelected = Boolean(activeId && f.id === activeId);
      const modified = f.modified_time ? f.modified_time.slice(0, 10) : "";
      const inspectBtn = el("button", {
        type: "button",
        class: "btn btn-xs",
        onClick: async () => {
          inspectBtn.textContent = "...";
          try {
            const info = await pickerState.serverClient.gdriveInspectFolder(f.id);
            const markers = [];
            if (info.has_schema) markers.push("schema.json");
            if (info.has_index) markers.push("index.json");
            if (info.has_graphs) markers.push("graphs/");
            if (info.has_deltas) markers.push("deltas/ (legacy)");
            setBanner(
              info.looks_like_kg
                ? `"${info.name}" looks like a KnowGraph directory (${markers.join(", ")}).`
                : `"${info.name}" does not contain schema.json or graphs/ at its root.`,
              info.looks_like_kg ? "ok" : "warn",
            );
          } catch (err) {
            setBanner(`Could not inspect folder: ${err.message}`, "error");
          } finally {
            inspectBtn.textContent = "Check";
          }
        },
      }, "Check");

      return el(
        "div",
        { class: `gdrive-folder-row${isSelected ? " selected" : ""}` },
        el(
          "div",
          { class: "gdrive-folder-meta" },
          el(
            "div",
            { class: "gdrive-folder-name" },
            el("span", null, f.name),
            f.shared ? el("span", { class: "pill pill-info" }, "shared") : null,
            isSelected ? el("span", { class: "pill pill-ok" }, "active") : null,
          ),
          el("div", { class: "muted-note wrap-any" }, `${f.id}${modified ? ` · ${modified}` : ""}`),
        ),
        el(
          "div",
          { class: "btn-row" },
          el("button", {
            type: "button",
            class: "btn btn-xs",
            onClick: () => {
              pickerState.mode = "browse";
              if (pickerState.breadcrumbs[pickerState.breadcrumbs.length - 1]?.id !== f.id) {
                pickerState.breadcrumbs.push({ id: f.id, name: f.name });
              }
              loadFolders();
            },
          }, "Open"),
          inspectBtn,
          el("button", {
            type: "button",
            class: "btn btn-xs btn-primary",
            onClick: () => selectFolder(f.id, f.name),
          }, "Select"),
        ),
      );
    }),
  );
}

async function loadFolders() {
  if (!pickerState.serverClient) return;
  pickerState.loading = true;
  renderBreadcrumbs();
  renderFolderList();
  try {
    const params = {};
    if (pickerState.mode === "shared") params.shared = "true";
    else if (pickerState.mode === "search" && pickerState.searchQuery.trim()) params.q = pickerState.searchQuery.trim();
    else params.parent_id = pickerState.breadcrumbs[pickerState.breadcrumbs.length - 1]?.id || "root";
    const res = await pickerState.serverClient.gdriveFolders(params);
    pickerState.folders = res.folders || [];
  } catch (err) {
    pickerState.folders = [];
    setBanner(`Failed listing Drive folders: ${err.message}`, "error");
  } finally {
    pickerState.loading = false;
    renderBreadcrumbs();
    renderFolderList();
  }
}

async function selectFolder(folderId, folderName = null) {
  setBanner(`Loading "${folderName || folderId}"...`, "info");
  try {
    const res = await pickerState.serverClient.gdriveSelectFolder(folderId, folderName, false);
    saveClientState({
      lastGdriveFolderId: res.selected_folder?.id || folderId,
      lastGdriveFolderName: res.selected_folder?.name || folderName || folderId,
    });
    pickerState.serverClient.clearCache();
    await refreshGDriveStatus();
    setBanner(`Loaded "${res.selected_folder.name}" (${res.total_partitions} partition(s)).`, "ok");
    getDialog()?.close();
    if (pickerState.onSourceChanged) await pickerState.onSourceChanged(res.selected_folder?.name || "Google Drive");
  } catch (err) {
    setBanner(`Failed selecting folder: ${err.message}`, "error");
  }
}

function renderModalState() {
  const s = pickerState.status;
  const unauth = document.getElementById("gdrive-unauth-pane");
  const auth = document.getElementById("gdrive-auth-pane");
  const loginBtn = document.getElementById("gdrive-login-btn");
  const note = document.getElementById("gdrive-unconfigured-note");
  const userLabel = document.getElementById("gdrive-user-label");
  const useLocal = document.getElementById("gdrive-use-local-btn");
  if (!s || !s.authenticated) {
    unauth?.classList.remove("hidden");
    auth?.classList.add("hidden");
    const configured = Boolean(s?.oauth_configured);
    if (loginBtn) loginBtn.disabled = !configured;
    note?.classList.toggle("hidden", configured);
    return;
  }
  unauth?.classList.add("hidden");
  auth?.classList.remove("hidden");
  if (userLabel) {
    const active = s.active_mode === "gdrive" && s.selected_folder
      ? `Drive: ${s.selected_folder.name}`
      : "Server default";
    userLabel.textContent = `${s.user?.name || "Google User"} (${s.user?.email || ""}) · ${active}`;
  }
  if (useLocal) useLocal.classList.toggle("hidden", !s.local_available || s.active_mode === "local");
}

export async function refreshGDriveStatus() {
  if (!pickerState.serverClient) return null;
  try {
    const status = await pickerState.serverClient.gdriveStatus();
    pickerState.status = status;
    setCsrfToken(status.csrf_token);
    renderModalState();
    return status;
  } catch {
    return null;
  }
}

export async function openGDriveModal({ errorMessage = "" } = {}) {
  const dlg = getDialog();
  if (!dlg) return;
  await refreshGDriveStatus();
  setBanner(errorMessage, errorMessage ? "error" : "info");
  if (!dlg.open) dlg.showModal();
  if (pickerState.status?.authenticated) {
    pickerState.breadcrumbs = [{ id: "root", name: "My Drive" }];
    pickerState.mode = "browse";
    await loadFolders();
  }
}

export function initGDriveModal({ serverClient, onSourceChanged } = {}) {
  pickerState.serverClient = serverClient;
  pickerState.onSourceChanged = onSourceChanged || null;
  const dlg = getDialog();
  if (!dlg) return;
  document.getElementById("gdrive-close-btn")?.addEventListener("click", () => dlg.close());
  document.getElementById("gdrive-login-btn")?.addEventListener("click", () => {
    window.location.assign("/api/v1/auth/gdrive/login");
  });
  document.getElementById("gdrive-tab-mydrive")?.addEventListener("click", () => {
    pickerState.mode = "browse";
    pickerState.breadcrumbs = [{ id: "root", name: "My Drive" }];
    loadFolders();
  });
  document.getElementById("gdrive-tab-shared")?.addEventListener("click", () => {
    pickerState.mode = "shared";
    loadFolders();
  });
  document.getElementById("gdrive-search-btn")?.addEventListener("click", () => {
    const q = document.getElementById("gdrive-search-input")?.value || "";
    pickerState.mode = q.trim() ? "search" : "browse";
    pickerState.searchQuery = q.trim();
    loadFolders();
  });
  document.getElementById("gdrive-search-input")?.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      document.getElementById("gdrive-search-btn")?.click();
    }
  });
  document.getElementById("gdrive-use-current-btn")?.addEventListener("click", () => {
    const cur = pickerState.breadcrumbs[pickerState.breadcrumbs.length - 1];
    if (cur && cur.id !== "root") selectFolder(cur.id, cur.name);
  });
  document.getElementById("gdrive-manual-select-btn")?.addEventListener("click", () => {
    const id = (document.getElementById("gdrive-manual-id-input")?.value || "").trim();
    if (!id) { setBanner("Enter a Google Drive folder ID first.", "warn"); return; }
    selectFolder(id, null);
  });
  document.getElementById("gdrive-use-local-btn")?.addEventListener("click", async () => {
    try {
      await pickerState.serverClient.gdriveUseLocal();
      pickerState.serverClient.clearCache();
      await refreshGDriveStatus();
      dlg.close();
      if (pickerState.onSourceChanged) await pickerState.onSourceChanged("Server Workspace");
    } catch (err) {
      setBanner(`Failed switching source: ${err.message}`, "error");
    }
  });
  document.getElementById("gdrive-logout-btn")?.addEventListener("click", async () => {
    try {
      await pickerState.serverClient.gdriveLogout(true);
      setCsrfToken(null);
      pickerState.serverClient.clearCache();
      await refreshGDriveStatus();
      setBanner("Signed out and cleared isolated cache.", "ok");
      if (pickerState.onSourceChanged) await pickerState.onSourceChanged("Server Workspace");
    } catch (err) {
      setBanner(`Sign out failed: ${err.message}`, "error");
    }
  });
}
