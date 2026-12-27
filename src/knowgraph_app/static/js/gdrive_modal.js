// Google Drive OAuth Login & Interactive Directory Picker (<dialog> modal)

import { api, clearClientCache, setCsrfToken } from "./api.js";

function esc(s) {
  return String(s ?? "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

const pickerState = {
  status: null,
  breadcrumbs: [{ id: "root", name: "My Drive" }],
  mode: "browse", // browse | shared | search
  searchQuery: "",
  folders: [],
  loading: false,
  onSourceChanged: null,
};

function getDialog() {
  return document.getElementById("gdrive-dialog");
}

function setBanner(message = "", kind = "info") {
  const el = document.getElementById("gdrive-status-banner");
  if (!el) return;
  if (!message) {
    el.className = "gdrive-banner hidden";
    el.textContent = "";
    return;
  }
  el.className = `gdrive-banner gdrive-banner-${kind}`;
  el.textContent = message;
}

export function updateGDriveButton(status) {
  const btn = document.getElementById("gdrive-btn");
  if (!btn || !status) return;
  if (status.authenticated && status.active_mode === "gdrive" && status.selected_folder) {
    btn.classList.add("gdrive-connected");
    btn.title = `Signed in as ${status.user?.email || "Google user"} · Viewing Drive folder: ${status.selected_folder.name}`;
    btn.innerHTML = `<span class="gdrive-dot"></span><span>Drive: ${esc(status.selected_folder.name)}</span>`;
  } else if (status.authenticated) {
    btn.classList.add("gdrive-connected");
    btn.title = `Signed in as ${status.user?.email || "Google user"} (click to pick a Drive folder)`;
    btn.innerHTML = `<span class="gdrive-dot"></span><span>Drive (${esc(status.user?.email || "Signed in")})</span>`;
  } else {
    btn.classList.remove("gdrive-connected");
    btn.title = "Sign in to Google Drive & pick a knowledge-graphs directory";
    btn.textContent = "Google Drive";
  }
}

function renderBreadcrumbs() {
  const host = document.getElementById("gdrive-breadcrumbs");
  if (!host) return;
  if (pickerState.mode === "shared") {
    host.innerHTML = `<span class="crumb-current">Shared with me</span>`;
    return;
  }
  if (pickerState.mode === "search") {
    host.innerHTML = `<span class="crumb-current">Search: "${esc(pickerState.searchQuery)}"</span>`;
    return;
  }
  host.innerHTML = pickerState.breadcrumbs
    .map((b, idx) => {
      const isLast = idx === pickerState.breadcrumbs.length - 1;
      if (isLast) {
        return `<span class="crumb-current">${esc(b.name)}</span>`;
      }
      return `<button type="button" class="crumb-btn" data-crumb-idx="${idx}">${esc(b.name)}</button><span class="crumb-sep">/</span>`;
    })
    .join("");

  host.querySelectorAll(".crumb-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      const idx = Number(btn.dataset.crumbIdx);
      pickerState.breadcrumbs = pickerState.breadcrumbs.slice(0, idx + 1);
      pickerState.mode = "browse";
      loadFolders();
    });
  });

  const useCurBtn = document.getElementById("gdrive-use-current-btn");
  if (useCurBtn) {
    const cur = pickerState.breadcrumbs[pickerState.breadcrumbs.length - 1];
    useCurBtn.disabled = !cur || cur.id === "root";
    useCurBtn.textContent = cur && cur.id !== "root" ? `Select "${cur.name}"` : "Select Current Folder";
  }
}

function renderFolderList() {
  const host = document.getElementById("gdrive-folder-list");
  if (!host) return;

  if (pickerState.loading) {
    host.innerHTML = `<div class="empty-state">Loading Google Drive directories...</div>`;
    return;
  }

  if (!pickerState.folders.length) {
    host.innerHTML = `<div class="empty-state">No folders found in this location.</div>`;
    return;
  }

  const activeId = pickerState.status?.selected_folder?.id || null;
  host.innerHTML = pickerState.folders
    .map((f) => {
      const isSelected = activeId && f.id === activeId;
      const modified = f.modified_time ? f.modified_time.slice(0, 10) : "";
      return `
        <div class="gdrive-folder-row ${isSelected ? "selected" : ""}" data-folder-id="${esc(f.id)}" data-folder-name="${esc(f.name)}">
          <div class="gdrive-folder-meta">
            <div class="gdrive-folder-name">
              <span class="folder-icon" aria-hidden="true">📁</span>
              <span>${esc(f.name)}</span>
              ${f.shared ? `<span class="pill pill-info">shared</span>` : ""}
              ${isSelected ? `<span class="pill pill-ok">active</span>` : ""}
            </div>
            <div class="muted-note">${esc(f.id)}${modified ? ` · modified ${esc(modified)}` : ""}</div>
          </div>
          <div class="btn-row">
            <button type="button" class="btn btn-xs gdrive-open-btn" data-folder-id="${esc(f.id)}" data-folder-name="${esc(f.name)}">Open</button>
            <button type="button" class="btn btn-xs gdrive-inspect-btn" data-folder-id="${esc(f.id)}">Check</button>
            <button type="button" class="btn btn-xs btn-primary gdrive-select-btn" data-folder-id="${esc(f.id)}" data-folder-name="${esc(f.name)}">Select</button>
          </div>
        </div>
      `;
    })
    .join("");

  host.querySelectorAll(".gdrive-open-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      const id = btn.dataset.folderId;
      const name = btn.dataset.folderName;
      pickerState.mode = "browse";
      if (pickerState.breadcrumbs[pickerState.breadcrumbs.length - 1]?.id !== id) {
        pickerState.breadcrumbs.push({ id, name });
      }
      loadFolders();
    });
  });

  host.querySelectorAll(".gdrive-inspect-btn").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const id = btn.dataset.folderId;
      btn.textContent = "...";
      try {
        const info = await api.gdriveInspectFolder(id);
        const markers = [];
        if (info.has_schema) markers.push("schema.json");
        if (info.has_index) markers.push("index.json");
        if (info.has_graphs) markers.push("graphs/");
        if (info.has_deltas) markers.push("deltas/");
        if (info.looks_like_kg) {
          setBanner(`"${info.name}" looks like a valid knowledge-graphs directory (${markers.join(", ")}).`, "ok");
        } else {
          setBanner(`"${info.name}" does not contain schema.json or graphs/ at its root.`, "warn");
        }
      } catch (err) {
        setBanner(`Could not inspect folder: ${err.message}`, "error");
      } finally {
        btn.textContent = "Check";
      }
    });
  });

  host.querySelectorAll(".gdrive-select-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      selectFolder(btn.dataset.folderId, btn.dataset.folderName);
    });
  });
}

async function loadFolders() {
  pickerState.loading = true;
  renderBreadcrumbs();
  renderFolderList();
  try {
    const params = {};
    if (pickerState.mode === "shared") {
      params.shared = "true";
    } else if (pickerState.mode === "search" && pickerState.searchQuery.trim()) {
      params.q = pickerState.searchQuery.trim();
    } else {
      const cur = pickerState.breadcrumbs[pickerState.breadcrumbs.length - 1];
      params.parent_id = cur ? cur.id : "root";
    }
    const res = await api.gdriveFolders(params);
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
  setBanner(`Compiling and loading "${folderName || folderId}" into your isolated cache...`, "info");
  try {
    const res = await api.gdriveSelectFolder(folderId, folderName, false);
    clearClientCache();
    await refreshGDriveStatus();
    setBanner(
      `Loaded "${res.selected_folder.name}" (${res.total_slugs} graph(s) in ${Number(res.elapsed_ms || 0).toFixed(1)} ms).`,
      "ok"
    );
    const dlg = getDialog();
    if (dlg?.open) dlg.close("selected");
    if (pickerState.onSourceChanged) {
      await pickerState.onSourceChanged();
    }
  } catch (err) {
    setBanner(`Failed selecting folder: ${err.message}`, "error");
  }
}

function renderModalState() {
  const status = pickerState.status;
  const unauthPane = document.getElementById("gdrive-unauth-pane");
  const authPane = document.getElementById("gdrive-auth-pane");
  const loginBtn = document.getElementById("gdrive-login-btn");
  const unconfiguredNote = document.getElementById("gdrive-unconfigured-note");
  const userLabel = document.getElementById("gdrive-user-label");
  const useLocalBtn = document.getElementById("gdrive-use-local-btn");

  if (!status || !status.authenticated) {
    unauthPane?.classList.remove("hidden");
    authPane?.classList.add("hidden");
    const configured = Boolean(status?.oauth_configured);
    if (loginBtn) loginBtn.disabled = !configured;
    unconfiguredNote?.classList.toggle("hidden", configured);
    return;
  }

  unauthPane?.classList.add("hidden");
  authPane?.classList.remove("hidden");
  if (userLabel) {
    const active =
      status.active_mode === "gdrive" && status.selected_folder
        ? `Viewing Drive: ${status.selected_folder.name}`
        : "Viewing Local FS";
    userLabel.textContent = `${status.user?.name || "Google User"} (${status.user?.email || ""}) · ${active}`;
  }
  if (useLocalBtn) {
    useLocalBtn.classList.toggle("hidden", !status.local_available || status.active_mode === "local");
  }
}

export async function refreshGDriveStatus() {
  try {
    const status = await api.gdriveStatus();
    pickerState.status = status;
    setCsrfToken(status.csrf_token);
    updateGDriveButton(status);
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
  if (errorMessage) {
    setBanner(errorMessage, "error");
  } else {
    setBanner("");
  }
  if (!dlg.open) {
    dlg.showModal();
  }
  if (pickerState.status?.authenticated) {
    pickerState.breadcrumbs = [{ id: "root", name: "My Drive" }];
    pickerState.mode = "browse";
    await loadFolders();
  }
}

export function initGDriveModal({ onSourceChanged } = {}) {
  pickerState.onSourceChanged = onSourceChanged || null;
  const dlg = getDialog();
  if (!dlg) return;

  // Reset returnValue on close per native <dialog> best practices
  dlg.addEventListener("close", () => {
    dlg.returnValue = "";
  });

  // Fallback light-dismiss for browsers without native <dialog closedby="any">
  if (!("closedBy" in HTMLDialogElement.prototype)) {
    let pressedOutside = false;
    const isOutside = (e) => {
      const r = dlg.getBoundingClientRect();
      return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
    };
    dlg.addEventListener("pointerdown", (e) => {
      pressedOutside = isOutside(e);
    });
    dlg.addEventListener("pointerup", (e) => {
      if (pressedOutside && isOutside(e)) dlg.close();
    });
  }

  document.getElementById("gdrive-btn")?.addEventListener("click", () => {
    openGDriveModal();
  });

  document.getElementById("gdrive-close-btn")?.addEventListener("click", () => {
    dlg.close("cancel");
  });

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
    if (!q.trim()) {
      pickerState.mode = "browse";
    } else {
      pickerState.mode = "search";
      pickerState.searchQuery = q.trim();
    }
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
    if (cur && cur.id !== "root") {
      selectFolder(cur.id, cur.name);
    }
  });

  document.getElementById("gdrive-manual-select-btn")?.addEventListener("click", () => {
    const inp = document.getElementById("gdrive-manual-id-input");
    const folderId = (inp?.value || "").trim();
    if (!folderId) {
      setBanner("Enter a Google Drive folder ID first.", "warn");
      return;
    }
    selectFolder(folderId, null);
  });

  document.getElementById("gdrive-use-local-btn")?.addEventListener("click", async () => {
    try {
      await api.gdriveUseLocal();
      clearClientCache();
      await refreshGDriveStatus();
      dlg.close("local");
      if (pickerState.onSourceChanged) {
        await pickerState.onSourceChanged();
      }
    } catch (err) {
      setBanner(`Could not switch to local: ${err.message}`, "error");
    }
  });

  document.getElementById("gdrive-logout-btn")?.addEventListener("click", async () => {
    try {
      await api.gdriveLogout(true);
      setCsrfToken(null);
      clearClientCache();
      await refreshGDriveStatus();
      setBanner("Signed out and cleared your isolated cache.", "ok");
      if (pickerState.onSourceChanged) {
        await pickerState.onSourceChanged();
      }
    } catch (err) {
      setBanner(`Sign out failed: ${err.message}`, "error");
    }
  });
}
