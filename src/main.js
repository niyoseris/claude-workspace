import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open, ask } from "@tauri-apps/plugin-dialog";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import "./style.css";

const $ = (selector) => document.querySelector(selector);
const TEXT_DECODER = new TextDecoder();

function log(line) {
  invoke("debug_log", { line: String(line) }).catch(() => {});
}

window.addEventListener("error", (event) => {
  log(`window.error: ${event.message} @ ${event.filename}:${event.lineno}`);
});
window.addEventListener("unhandledrejection", (event) => {
  log(`unhandledrejection: ${event.reason}`);
});
log("module loaded");

const DEFAULT_MODEL = "deepseek-v4.1-flash:cloud";
const DEFAULT_EFFORT = "high";
const DEFAULT_THINKING = "auto";

const TERM_THEME = {
  background: "#ffffff",
  foreground: "#24292f",
  cursor: "#0969da",
  cursorAccent: "#ffffff",
  selectionBackground: "#cfe8ff",
  black: "#24292f",
  red: "#cf222e",
  green: "#116329",
  yellow: "#7d4e00",
  blue: "#0969da",
  magenta: "#8250df",
  cyan: "#1b7c83",
  white: "#6e7781",
  brightBlack: "#57606a",
  brightRed: "#a40e26",
  brightGreen: "#1a7f37",
  brightYellow: "#7d4e00",
  brightBlue: "#218bff",
  brightMagenta: "#a475f9",
  brightCyan: "#3192aa",
  brightWhite: "#8c959f",
};

let appState = {
  workspaces: [],
  lastModel: null,
  lastEffort: DEFAULT_EFFORT,
  lastThinking: DEFAULT_THINKING,
  lastWorkspaceId: null,
};
let selectedId = null;
let sessions = [];
let loadingSessions = false;
let loadingProcesses = false;
let saveTimer = null;
let rightPanel = "sessions";
let filesDirty = true;
let fileLoadToken = 0;
let lastTaskTabId = null;

/** id -> { id, workspacePath, workspaceName, model, effort, resumeId, ended, exitCode, terminal, fitAddon, pane } */
const terminals = new Map();
let activeTabId = null;

function activeTab() {
  return activeTabId ? terminals.get(activeTabId) : null;
}

function tabList() {
  return [...terminals.values()];
}

/** Sadece seçili workspace'e ait sekmeler görünür. */
function visibleTabs() {
  const workspace = selectedWorkspace();
  if (!workspace) return [];
  return tabList().filter((tab) => tab.workspacePath === workspace.path);
}

function workspaceLiveCount(path) {
  return tabList().filter((tab) => !tab.ended && tab.workspacePath === path).length;
}

function workspaceCountBadge(count) {
  const badge = document.createElement("span");
  badge.className = "ws-session-count";
  badge.textContent = String(count);
  badge.title = `${count} açık oturum`;
  badge.setAttribute("aria-label", `${count} açık oturum`);
  return badge;
}

function updateWorkspaceCounts() {
  for (const row of document.querySelectorAll(".workspace-item")) {
    const workspace = appState.workspaces.find(
      (item) => item.id === row.dataset.workspaceId
    );
    const count = workspace ? workspaceLiveCount(workspace.path) : 0;
    let badge = row.querySelector(".ws-session-count");
    if (count > 0) {
      if (!badge) {
        badge = workspaceCountBadge(count);
        const remove = row.querySelector(".ws-remove");
        row.insertBefore(badge, remove);
      }
      badge.textContent = String(count);
      badge.title = `${count} açık oturum`;
      badge.setAttribute("aria-label", `${count} açık oturum`);
    } else if (badge) {
      badge.remove();
    }
  }
}

function liveTabCount() {
  return tabList().filter((tab) => !tab.ended).length;
}

function shortModel(model) {
  return String(model || "").replace(/:cloud$/, "").replace(/-cloud$/, "");
}

function setStatus(text) {
  $("#status").textContent = text;
}

function showPermissionBanner(detail) {
  $("#permission-text").textContent =
    detail ||
    "Klasör erişimi engellendi (EPERM). macOS Gizlilik ve Güvenlik → Dosyalar ve Klasörler bölümünde Claude Workspace'e Desktop/Documents izni verin; gerekirse Tam Disk Erişimi'ne ekleyin. Sonra oturumu yeniden başlatın.";
  $("#permission-banner").hidden = false;
}

function scheduleSave() {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => {
    invoke("save_state", { state: appState }).catch((error) => {
      setStatus(`Ayarlar kaydedilemedi: ${error}`);
    });
  }, 120);
}

function selectedWorkspace() {
  return appState.workspaces.find((workspace) => workspace.id === selectedId) || null;
}

function normalizeState(raw) {
  const state = raw || {};
  return {
    workspaces: Array.isArray(state.workspaces) ? state.workspaces : [],
    lastModel: state.lastModel || null,
    lastEffort: state.lastEffort || DEFAULT_EFFORT,
    lastThinking: state.lastThinking || DEFAULT_THINKING,
    lastWorkspaceId: state.lastWorkspaceId || null,
  };
}

/* ── Workspaces ─────────────────────────────────────────── */

function renderWorkspaces() {
  const list = $("#workspace-list");
  list.replaceChildren();

  if (appState.workspaces.length === 0) {
    const empty = document.createElement("div");
    empty.className = "empty-list";
    empty.textContent = "Henüz workspace yok. Bir klasör ekle.";
    list.append(empty);
    return;
  }

  for (const workspace of appState.workspaces) {
    const row = document.createElement("div");
    row.className = "workspace-item" + (workspace.id === selectedId ? " active" : "");
    row.dataset.workspaceId = workspace.id;
    row.setAttribute("role", "listitem");

    const main = document.createElement("button");
    main.className = "ws-main";
    main.type = "button";
    main.title = workspace.path;

    const name = document.createElement("span");
    name.className = "ws-name";
    name.textContent = workspace.name;

    const path = document.createElement("span");
    path.className = "ws-path";
    path.textContent = compactPath(workspace.path);

    main.append(name, path);
    main.addEventListener("click", () => selectWorkspace(workspace.id));

    const remove = document.createElement("button");
    remove.className = "ws-remove";
    remove.type = "button";
    remove.title = "Workspace'i kaldır";
    remove.setAttribute("aria-label", `${workspace.name} workspace'ini kaldır`);
    remove.textContent = "×";
    remove.addEventListener("click", (event) => {
      event.stopPropagation();
      removeWorkspace(workspace);
    });

    row.append(main);
    const liveCount = workspaceLiveCount(workspace.path);
    if (liveCount > 0) row.append(workspaceCountBadge(liveCount));
    row.append(remove);
    bindWorkspaceDrop(row, workspace);
    list.append(row);
  }
}

function bindWorkspaceDrop(row, workspace) {
  row.addEventListener("dragover", (event) => {
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
    row.classList.add("drop-target");
  });
  row.addEventListener("dragleave", () => row.classList.remove("drop-target"));
  row.addEventListener("drop", (event) => {
    event.preventDefault();
    row.classList.remove("drop-target");
    const raw =
      event.dataTransfer?.getData("application/x-claude-session") ||
      event.dataTransfer?.getData("text/plain");
    if (!raw) return;
    let payload;
    try {
      payload = JSON.parse(raw);
    } catch {
      return;
    }
    moveSessionTo(payload, workspace);
  });
}

function compactPath(path) {
  if (!path) return "—";
  const parts = path.split("/").filter(Boolean);
  if (parts.length <= 3) return path;
  return `…/${parts.slice(-2).join("/")}`;
}

function renderHeader() {
  const workspace = selectedWorkspace();
  $("#workspace-name").textContent = workspace ? workspace.name : "Workspace seç";
  $("#workspace-path").textContent = workspace ? workspace.path : "—";
  $("#new-session").disabled = !workspace;
}

async function selectWorkspace(id, persist = true, syncActive = true) {
  const workspace = appState.workspaces.find((item) => item.id === id);
  if (!workspace) return;
  selectedId = id;
  closeFileModal();
  workspace.lastUsed = Date.now();
  appState.lastWorkspaceId = id;
  if (persist) scheduleSave();
  renderWorkspaces();
  renderHeader();
  await loadSessions();
  filesDirty = true;
  if (rightPanel === "files") renderFileTree();
  if (syncActive) syncActiveTabToWorkspace();
  else {
    renderTabs();
    updateStatus();
  }
}

/**
 * Seçili workspace değiştiğinde terminali de o workspace'e bağlar.
 * Başka workspace'in sekmesi açık kalsaydı yanlışlıkla oraya yazı yazılırdı.
 */
function syncActiveTabToWorkspace() {
  const workspace = selectedWorkspace();
  const active = activeTab();

  if (active && (!workspace || active.workspacePath !== workspace.path)) {
    for (const tab of tabList()) {
      tab.pane.classList.remove("active");
      try {
        tab.terminal.blur();
      } catch {
        /* terminal hazır değil */
      }
    }
    activeTabId = null;
    if (document.activeElement instanceof HTMLElement) {
      document.activeElement.blur();
    }
  }

  if (!activeTab()) {
    const candidates = visibleTabs().sort(
      (left, right) =>
        (right.lastFocusedAt || right.startedAt || 0) -
        (left.lastFocusedAt || left.startedAt || 0)
    );
    const candidate = candidates[0];
    if (candidate) {
      switchTab(candidate.id, false, false);
      return;
    }
    $("#terminal-empty").classList.remove("hidden");
    $("#terminal-empty-text").textContent = workspace
      ? "Bu workspace'te açık oturum yok. Yeni session başlat veya başka workspace'e geç."
      : "Bir workspace seç.";
    renderTabs();
    updateStatus();
    if (rightPanel === "processes") loadProcesses();
    return;
  }

  $("#terminal-empty").classList.add("hidden");
}

async function addWorkspace() {
  let picked;
  try {
    picked = await open({
      directory: true,
      multiple: false,
      title: "Claude Code çalışma klasörü seç",
    });
  } catch (error) {
    setStatus(`Klasör seçilemedi: ${error}`);
    return;
  }
  if (!picked || Array.isArray(picked)) return;

  const existing = appState.workspaces.find((workspace) => workspace.path === picked);
  if (existing) {
    await selectWorkspace(existing.id);
    return;
  }

  const parts = picked.split("/").filter(Boolean);
  const workspace = {
    id: crypto.randomUUID(),
    path: picked,
    name: parts[parts.length - 1] || picked,
    lastUsed: Date.now(),
  };
  appState.workspaces.push(workspace);
  appState.workspaces.sort((a, b) => (b.lastUsed || 0) - (a.lastUsed || 0));
  scheduleSave();
  await selectWorkspace(workspace.id, false);
  scheduleSave();
}

async function moveSessionTo(payload, workspace) {
  const sessionId = payload?.sessionId;
  const sourceWorkspace = payload?.sourceWorkspace;
  if (!sessionId || !sourceWorkspace) return;
  if (sourceWorkspace === workspace.path) {
    setStatus("Session zaten bu workspace'te.");
    return;
  }
  if (liveTabForSession(sessionId)) {
    setStatus("Açık oturum taşınamaz; önce sekmeyi kapat.");
    return;
  }
  const unlinked = tabList().some(
    (tab) => !tab.ended && tab.workspacePath === sourceWorkspace && !tab.resumeId
  );
  if (unlinked) {
    setStatus("Bu workspace'te henüz session dosyasına bağlanmamış açık oturum var.");
    return;
  }

  const session = sessions.find((item) => item.id === sessionId);
  if (session?.lastActive && Date.now() - session.lastActive < 60000) {
    setStatus(
      "Bu session az önce aktif. Başka bir terminalde açıksa önce kapat; açık session taşınırsa sonraki mesajlar kaybolur."
    );
    return;
  }
  const title = session?.title || sessionId.slice(0, 8);
  let confirmed = false;
  try {
    confirmed = await ask(
      `"${title}" session'ı "${workspace.name}" workspace'ine taşınsın mı?\n\nSession dosyası ve varsa tool-results klasörü taşınır; kaynak dosyanın yedeği alınır.`,
      {
        title: "Session taşı",
        kind: "warning",
        okLabel: "Taşı",
        cancelLabel: "Vazgeç",
      }
    );
  } catch {
    confirmed = false;
  }
  if (!confirmed) return;

  try {
    await invoke("move_session", {
      sourceWorkspace,
      targetWorkspace: workspace.path,
      sessionId,
    });
    const ended = tabList().find((tab) => tab.resumeId === sessionId && tab.ended);
    if (ended) await closeTab(ended);
    setStatus(`Session "${workspace.name}" workspace'ine taşındı.`);
    await loadSessions();
    filesDirty = true;
  } catch (error) {
    setStatus(`Session taşınamadı: ${error}`);
  }
}

async function removeWorkspace(workspace) {
  const confirmed = await ask(
    `"${workspace.name}" workspace listesinden kaldırılsın mı?\n\nKlasör ve session dosyaları silinmez.`,
    {
      title: "Claude Workspace",
      kind: "warning",
      okLabel: "Kaldır",
      cancelLabel: "Vazgeç",
    }
  );
  if (!confirmed) return;
  appState.workspaces = appState.workspaces.filter((item) => item.id !== workspace.id);
  if (selectedId === workspace.id) {
    selectedId = appState.workspaces[0]?.id || null;
    appState.lastWorkspaceId = selectedId;
  }
  scheduleSave();
  renderWorkspaces();
  renderHeader();
  if (selectedId) await selectWorkspace(selectedId, false);
  else {
    sessions = [];
    renderSessions();
    if (!activeTab()) $("#terminal-empty").classList.remove("hidden");
  }
}

/* ── Models ─────────────────────────────────────────────── */

async function loadModels() {
  const input = $("#model-input");
  const options = $("#model-options");
  try {
    const response = await invoke("list_models");
    const models = Array.isArray(response?.models) ? response.models : [];
    options.replaceChildren();
    for (const model of models) {
      const option = document.createElement("option");
      option.value = model.name;
      if (model.source) option.label = model.source;
      options.append(option);
    }
    input.value = appState.lastModel || DEFAULT_MODEL;
    $("#model-warning").textContent = response?.warning || "";
    log(`models: ${models.length}${response?.warning ? ` (${response.warning})` : ""}`);
    await loadModelThinking(input.value);
  } catch (error) {
    input.value = appState.lastModel || DEFAULT_MODEL;
    $("#model-warning").textContent = `Model listesi alınamadı: ${error}`;
    for (const name of fallbackModels()) {
      const option = document.createElement("option");
      option.value = name;
      options.append(option);
    }
    await loadModelThinking(input.value);
  }
}

let modelThinkingDefault = DEFAULT_EFFORT;

function setThinkingChoice(choice) {
  const select = $("#thinking-select");
  if ([...select.options].some((option) => option.value === choice)) {
    select.value = choice;
  } else {
    select.value = "auto";
  }
}

function resolveThinkingChoice(choice) {
  const fallback =
    typeof modelThinkingDefault === "string" &&
    modelThinkingDefault !== "true" &&
    modelThinkingDefault !== "false"
      ? modelThinkingDefault
      : DEFAULT_EFFORT;
  if (choice === "off") return { thinking: "off", effort: fallback };
  if (
    choice === "auto" ||
    choice === "true" ||
    choice === undefined ||
    choice === null ||
    choice === ""
  ) {
    return { thinking: "auto", effort: fallback };
  }
  if (choice === "ultracode") return { thinking: "auto", effort: "ultracode" };
  return { thinking: "auto", effort: choice };
}

async function loadModelThinking(model) {
  const select = $("#thinking-select");
  const current = select.value || "auto";
  let values = [];
  let defaultLevel = null;

  try {
    const info = await invoke("model_thinking", { model });
    values = Array.isArray(info?.values) ? info.values : [];
    defaultLevel = info?.default ?? null;
  } catch {
    values = ["low", "medium", "high", "xhigh", "max"];
    defaultLevel = "high";
  }

  modelThinkingDefault = defaultLevel;
  const options = [
    {
      value: "auto",
      label: `otomatik${
        typeof defaultLevel === "string" ? ` (${defaultLevel})` : ""
      }`,
    },
    { value: "off", label: "kapalı" },
  ];
  const seen = new Set(["auto", "off"]);

  for (const value of values) {
    if (value === false) continue;
    if (value === true) {
      if (!seen.has("true")) {
        options.push({ value: "true", label: "açık" });
        seen.add("true");
      }
      continue;
    }
    if (typeof value !== "string") continue;
    const level = value.trim();
    if (!level || seen.has(level)) continue;
    options.push({ value: level, label: level });
    seen.add(level);
  }

  if (!seen.has("ultracode")) {
    options.push({ value: "ultracode", label: "ultracode" });
  }

  select.replaceChildren(
    ...options.map((option) => {
      const element = document.createElement("option");
      element.value = option.value;
      element.textContent = option.label;
      return element;
    })
  );
  setThinkingChoice(current);
}

function fallbackModels() {
  return [
    DEFAULT_MODEL,
    "deepseek-v4-pro",
    "glm-5.3-flash:cloud",
    "glm-5.3",
    "kimi-k3.1-pro:cloud",
    "gemma4:31b-cloud",
    "qwen3.8:27b",
    "minimax-m3.1-flash",
  ];
}

/* ── Sessions ───────────────────────────────────────────── */

function formatDate(iso) {
  if (!iso) return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "—";
  return new Intl.DateTimeFormat("tr-TR", {
    day: "2-digit",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  }).format(date);
}

function relativeTime(ms) {
  if (!ms) return "—";
  const diff = Math.max(0, Date.now() - ms);
  const minutes = Math.floor(diff / 60000);
  if (minutes < 1) return "az önce";
  if (minutes < 60) return `${minutes} dk önce`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} sa önce`;
  const days = Math.floor(hours / 24);
  if (days < 30) return `${days} gün önce`;
  return new Intl.DateTimeFormat("tr-TR", { day: "2-digit", month: "short" }).format(new Date(ms));
}

function formatTokens(value) {
  const number = Number(value) || 0;
  if (number >= 1_000_000) return `${(number / 1_000_000).toFixed(1)}m`;
  if (number >= 1000) return `${(number / 1000).toFixed(1)}k`;
  return String(number);
}

function formatDuration(ms) {
  const value = Number(ms) || 0;
  if (value < 60_000) return `${(value / 1000).toFixed(1)} sn`;
  const minutes = Math.floor(value / 60_000);
  const seconds = Math.round((value % 60_000) / 1000);
  return `${minutes} dk ${seconds} sn`;
}

function liveTabForSession(sessionId) {
  return tabList().find((tab) => tab.resumeId === sessionId && !tab.ended) || null;
}

function parseTime(value) {
  const time = Date.parse(value || "");
  return Number.isNaN(time) ? null : time;
}

/**
 * Yeni açılan bir sekmenin Claude session dosyası biraz gecikmeyle oluşur.
 * Dosya göründüğünde sekmeye bağla; böylece listeden tıklamak aynı session'ı
 * ikinci kez açmaz, var olan sekmeye geçer.
 */
function linkNewTabsToSessions() {
  const workspace = selectedWorkspace();
  if (!workspace) return;

  const used = new Set(tabList().map((tab) => tab.resumeId).filter(Boolean));
  let changed = false;

  for (const tab of tabList()) {
    if (tab.resumeId || tab.ended || tab.workspacePath !== workspace.path) continue;
    const candidates = sessions
      .filter((session) => !used.has(session.id))
      .map((session) => ({
        session,
        at: parseTime(session.startedAt) ?? session.lastActive,
      }))
      .filter(
        ({ at }) =>
          at >= tab.startedAt - 5000 && at <= Date.now() + 5000
      )
      .sort(
        (left, right) =>
          Math.abs(left.at - tab.startedAt) - Math.abs(right.at - tab.startedAt)
      );

    const picked = candidates[0]?.session;
    if (picked) {
      tab.resumeId = picked.id;
      used.add(picked.id);
      changed = true;
    }
  }

  if (changed) renderTabs();
}

function renderSessions() {
  const list = $("#session-list");
  list.replaceChildren();
  $("#session-count").textContent = sessions.length ? String(sessions.length) : "";

  if (!selectedWorkspace()) {
    const empty = document.createElement("div");
    empty.className = "empty-list";
    empty.textContent = "Önce bir workspace seç.";
    list.append(empty);
    return;
  }

  if (sessions.length === 0) {
    const empty = document.createElement("div");
    empty.className = "empty-list";
    empty.textContent = "Bu klasörde henüz session yok. “Yeni session” ile başla.";
    list.append(empty);
    return;
  }

  for (const session of sessions) {
    const live = liveTabForSession(session.id);
    const item = document.createElement("button");
    item.type = "button";
    item.className = "session-item" + (live ? " active" : "");
    item.title = `${session.id}\n${session.startedAt || ""}\nSürükleyerek başka workspace'e taşı`;
    item.setAttribute("role", "listitem");

    let suppressClick = false;
    item.addEventListener("click", (event) => {
      if (suppressClick) {
        event.preventDefault();
        event.stopPropagation();
        return;
      }
      resumeSession(session);
    });
    item.addEventListener("pointerdown", (event) => {
      startSessionDrag(
        event,
        item,
        session,
        () => {
          suppressClick = true;
        },
        () => {
          setTimeout(() => {
            suppressClick = false;
          }, 120);
        }
      );
    });

    const title = document.createElement("span");
    title.className = "session-title";
    title.textContent = session.title || "Yeni session";

    const meta = document.createElement("span");
    meta.className = "session-meta";

    if (live) {
      const dot = document.createElement("span");
      dot.className = "live-dot";
      dot.title = "Açık";
      meta.append(dot);
    }

    const started = document.createElement("span");
    started.textContent = formatDate(session.startedAt);
    meta.append(started);

    const separator = document.createElement("span");
    separator.className = "dot";
    separator.textContent = "·";
    meta.append(separator);

    const last = document.createElement("span");
    last.textContent = relativeTime(session.lastActive);
    meta.append(last);

    const sessionTab = tabList().find((tab) => tab.resumeId === session.id);
    const effort = sessionTab?.effort || session.effort;
    const effortBadge = document.createElement("span");
    effortBadge.className = "session-effort" + (effort ? "" : " unknown");
    effortBadge.textContent = effort || "—";
    effortBadge.title = effort ? `Effort: ${effort}` : "Effort bilinmiyor";
    meta.append(effortBadge);

    const stats = session.stats;
    const thinkingMode = sessionTab?.thinking || stats?.thinkingMode;
    if (thinkingMode === "off") {
      const thinkingBadge = document.createElement("span");
      thinkingBadge.className = "session-thinking";
      thinkingBadge.textContent = "düşünme kapalı";
      meta.append(thinkingBadge);
    }

    item.append(title, meta);

    if (stats && stats.requests) {
      const thinkingText =
        thinkingMode === "off"
          ? "düşünme kapalı"
          : stats.thinkingTokens > 0
            ? `${formatTokens(stats.thinkingTokens)} düşünme`
            : stats.thinkingMs > 0
              ? `düşünme ${formatDuration(stats.thinkingMs)}`
              : "düşünme yok";
      const statsLine = document.createElement("span");
      statsLine.className = "session-stats";
      statsLine.textContent = `${formatTokens(stats.totalTokens)} token · ${thinkingText} · ${formatDuration(
        stats.activeMs
      )}`;
      statsLine.title =
        `giriş ${stats.inputTokens} · çıkış ${stats.outputTokens} · ` +
        `cache okuma ${stats.cacheReadTokens} · cache yazma ${stats.cacheCreationTokens} · ` +
        `düşünme tokenı ${
          stats.thinkingTokens > 0 ? stats.thinkingTokens : "sağlayıcı bildirmedi"
        } / ${formatDuration(stats.thinkingMs)} · ${stats.requests} istek`;
      item.append(statsLine);
    }
    list.append(item);
  }
}

function startSessionDrag(event, item, session, onDragStart, onDragEnd) {
  if (event.button !== 0) return;
  const workspace = selectedWorkspace();
  if (!workspace) return;

  const startX = event.clientX;
  const startY = event.clientY;
  const pointerId = event.pointerId;
  const payload = {
    sessionId: session.id,
    sourceWorkspace: workspace.path,
    title: session.title,
  };

  let active = false;
  let ghost = null;
  let lastRow = null;

  const move = (moveEvent) => {
    if (moveEvent.pointerId !== pointerId) return;
    if (!active) {
      if (Math.hypot(moveEvent.clientX - startX, moveEvent.clientY - startY) < 6) {
        return;
      }
      active = true;
      onDragStart();
      item.classList.add("dragging");
      ghost = document.createElement("div");
      ghost.className = "drag-ghost";
      ghost.textContent = session.title || session.id.slice(0, 8);
      document.body.append(ghost);
    }

    moveEvent.preventDefault();
    ghost.style.left = `${moveEvent.clientX + 14}px`;
    ghost.style.top = `${moveEvent.clientY + 12}px`;

    const element = document.elementFromPoint(moveEvent.clientX, moveEvent.clientY);
    const row = element?.closest?.(".workspace-item") || null;
    if (row !== lastRow) {
      lastRow?.classList.remove("drop-target");
      row?.classList.add("drop-target");
      lastRow = row;
    }
  };

  const finish = async (upEvent) => {
    document.removeEventListener("pointermove", move);
    document.removeEventListener("pointerup", finish);
    document.removeEventListener("pointercancel", finish);
    if (!active) return;

    upEvent.preventDefault();
    const element = document.elementFromPoint(upEvent.clientX, upEvent.clientY);
    const row = element?.closest?.(".workspace-item") || null;
    lastRow?.classList.remove("drop-target");
    ghost?.remove();
    item.classList.remove("dragging");
    onDragEnd();

    if (row?.dataset.workspaceId) {
      const target = appState.workspaces.find(
        (workspace) => workspace.id === row.dataset.workspaceId
      );
      if (target) await moveSessionTo(payload, target);
    }
  };

  document.addEventListener("pointermove", move);
  document.addEventListener("pointerup", finish);
  document.addEventListener("pointercancel", finish);
}

async function loadSessions() {
  const workspace = selectedWorkspace();
  if (!workspace || loadingSessions) return;
  loadingSessions = true;
  try {
    const result = await invoke("list_sessions", { workspace: workspace.path });
    sessions = Array.isArray(result) ? result : [];
    linkNewTabsToSessions();
    renderSessions();
  } catch (error) {
    sessions = [];
    renderSessions();
    setStatus(`Session listesi alınamadı: ${error}`);
  } finally {
    loadingSessions = false;
  }
}

/* ── Files ──────────────────────────────────────────────── */

function emptyList(text) {
  const empty = document.createElement("div");
  empty.className = "empty-list";
  empty.textContent = text;
  return empty;
}

function formatBytes(size) {
  if (!size) return "";
  if (size < 1024) return `${size} B`;
  if (size < 1024 * 1024) return `${(size / 1024).toFixed(1)} KB`;
  return `${(size / (1024 * 1024)).toFixed(1)} MB`;
}

function setPanel(panel) {
  rightPanel = panel;
  const sessionsActive = panel === "sessions";
  const filesActive = panel === "files";
  const processesActive = panel === "processes";

  $("#panel-tab-sessions").classList.toggle("active", sessionsActive);
  $("#panel-tab-files").classList.toggle("active", filesActive);
  $("#panel-tab-processes").classList.toggle("active", processesActive);
  $("#panel-tab-sessions").setAttribute("aria-selected", sessionsActive ? "true" : "false");
  $("#panel-tab-files").setAttribute("aria-selected", filesActive ? "true" : "false");
  $("#panel-tab-processes").setAttribute("aria-selected", processesActive ? "true" : "false");
  $("#sessions-view").hidden = !sessionsActive;
  $("#files-view").hidden = !filesActive;
  $("#processes-view").hidden = !processesActive;

  if (sessionsActive) loadSessions();
  else if (filesActive) {
    if (filesDirty) renderFileTree();
  } else loadProcesses();
}

async function renderFileTree() {
  const tree = $("#file-tree");
  const workspace = selectedWorkspace();
  const token = ++fileLoadToken;
  tree.replaceChildren();

  if (!workspace) {
    tree.append(emptyList("Önce bir workspace seç."));
    return;
  }

  filesDirty = false;
  tree.append(emptyList("Yükleniyor…"));
  try {
    const entries = await invoke("list_dir", { workspace: workspace.path, relative: "" });
    if (token !== fileLoadToken) return;
    tree.replaceChildren();
    if (!entries.length) {
      tree.append(emptyList("Bu klasör boş."));
      return;
    }
    log(`files: ${entries.length}`);
    for (const entry of entries) tree.append(fileRow(entry, 0, workspace.path, token));
  } catch (error) {
    if (token !== fileLoadToken) return;
    tree.replaceChildren(emptyList(`Dosyalar okunamadı: ${error}`));
  }
}

function fileRow(entry, depth, workspacePath, token) {
  const wrap = document.createElement("div");
  const row = document.createElement("button");
  row.type = "button";
  row.className = "file-row";
  row.style.paddingLeft = `${6 + depth * 14}px`;
  row.title = entry.path || entry.name;

  const chevron = document.createElement("span");
  chevron.className = "chevron";
  chevron.textContent = entry.isDir ? "▸" : "";

  const icon = document.createElement("span");
  icon.className = "file-icon";
  icon.textContent = entry.isDir ? "▤" : "·";

  const name = document.createElement("span");
  name.className = "file-name";
  name.textContent = entry.name;

  row.append(chevron, icon, name);
  if (!entry.isDir && entry.size) {
    const size = document.createElement("span");
    size.className = "file-size";
    size.textContent = formatBytes(entry.size);
    row.append(size);
  }

  let children = null;
  let loaded = false;

  row.addEventListener("click", async () => {
    if (!entry.isDir) {
      previewFile(entry);
      return;
    }
    if (loaded && children) {
      children.hidden = !children.hidden;
      chevron.textContent = children.hidden ? "▸" : "▾";
      return;
    }

    loaded = true;
    chevron.textContent = "▾";
    children = document.createElement("div");
    children.className = "file-children";
    children.append(emptyList("Yükleniyor…"));
    wrap.append(children);
    await loadFileChildren(entry.path, depth + 1, children, workspacePath, token);
  });

  wrap.append(row);
  return wrap;
}

async function loadFileChildren(relative, depth, container, workspacePath, token) {
  try {
    const entries = await invoke("list_dir", { workspace: workspacePath, relative });
    if (token !== fileLoadToken) return;
    container.replaceChildren();
    if (!entries.length) {
      container.append(emptyList("Boş klasör."));
      return;
    }
    for (const entry of entries) {
      container.append(fileRow(entry, depth, workspacePath, token));
    }
  } catch (error) {
    if (token !== fileLoadToken) return;
    container.replaceChildren(emptyList(`Okunamadı: ${error}`));
  }
}

async function previewFile(entry) {
  const workspace = selectedWorkspace();
  if (!workspace) return;
  const modal = $("#file-modal");
  const title = $("#file-modal-title");
  const meta = $("#file-modal-meta");
  const content = $("#file-modal-content");

  title.textContent = entry.path;
  meta.textContent = "Yükleniyor…";
  content.textContent = "";
  modal.hidden = false;
  $("#file-modal-close").focus();

  try {
    const preview = await invoke("read_file", {
      workspace: workspace.path,
      relative: entry.path,
    });
    title.textContent = preview.path;
    const notes = [formatBytes(preview.size)];
    if (preview.binary) notes.push("ikili dosya");
    if (preview.truncated) notes.push("ilk 256 KB");
    meta.textContent = notes.filter(Boolean).join(" · ");
    content.textContent = preview.binary
      ? "İkili dosya — metin önizlemesi yok."
      : preview.text || "";
  } catch (error) {
    meta.textContent = "";
    content.textContent = `Açılamadı: ${error}`;
  }
}

function closeFileModal() {
  $("#file-modal").hidden = true;
}

/* ── Processes ──────────────────────────────────────────── */

function formatKb(kb) {
  if (!kb) return "0 KB";
  if (kb < 1024) return `${kb} KB`;
  const mb = kb / 1024;
  return `${mb >= 100 ? mb.toFixed(0) : mb.toFixed(1)} MB`;
}

function processStateInfo(state) {
  const first = String(state || "").charAt(0).toUpperCase();
  const map = {
    R: { label: "çalışıyor", className: "running" },
    S: { label: "bekliyor", className: "sleeping" },
    I: { label: "boşta", className: "sleeping" },
    T: { label: "durdu", className: "stopped" },
    Z: { label: "zombi", className: "zombie" },
  };
  return map[first] || { label: "diğer", className: "sleeping" };
}

async function loadProcesses() {
  const tree = $("#process-tree");
  if (loadingProcesses) return;
  const tab = activeTab();
  if (!tab) {
    $("#process-count").textContent = "";
    tree.replaceChildren(emptyList("Aktif oturum yok."));
    return;
  }
  if (tab.ended) {
    $("#process-count").textContent = "";
    tree.replaceChildren(emptyList("Oturum kapandı; çalışan süreç yok."));
    return;
  }

  loadingProcesses = true;
  try {
    const list = await invoke("session_processes", { id: tab.id });
    if (activeTabId !== tab.id || rightPanel !== "processes") return;
    renderProcesses(Array.isArray(list) ? list : []);
  } catch (error) {
    if (activeTabId === tab.id && rightPanel === "processes") {
      tree.replaceChildren(emptyList(`Süreçler okunamadı: ${error}`));
    }
  } finally {
    loadingProcesses = false;
  }
}

function renderProcesses(list) {
  const tree = $("#process-tree");
  tree.replaceChildren();
  $("#process-count").textContent = list.length ? String(list.length) : "";

  if (!list.length) {
    tree.append(emptyList("Bu oturum için çalışan süreç bulunamadı."));
    return;
  }

  for (const process of list) {
    const row = document.createElement("div");
    row.className = "process-row";
    row.style.paddingLeft = `${6 + process.depth * 14}px`;
    row.title = process.command;

    const head = document.createElement("div");
    head.className = "process-head";

    const state = processStateInfo(process.state);
    const stateBadge = document.createElement("span");
    stateBadge.className = `process-state ${state.className}`;
    stateBadge.textContent = state.label;
    stateBadge.title = `ps state: ${process.state}`;

    const command = document.createElement("span");
    command.className = "process-command";
    command.textContent = process.command;

    head.append(stateBadge, command);

    const meta = document.createElement("span");
    meta.className = "process-meta";
    meta.textContent = `PID ${process.pid} · CPU ${process.cpu.toFixed(1)}% · ${formatKb(
      process.rssKb
    )} · ${process.elapsed}`;

    row.append(head, meta);
    tree.append(row);
  }
}

/* ── Terminal tabs ──────────────────────────────────────── */

function fitTerminal(tab) {
  if (!tab) return;
  try {
    tab.fitAddon.fit();
  } catch {
    /* pane henüz ölçülmedi */
  }
}

function updateStatus() {
  const tab = activeTab();
  const live = liveTabCount();
  if (tab) {
    const parts = [tab.workspaceName, shortModel(tab.model), `effort=${tab.effort}`];
    if (tab.ended) parts.push("kapandı");
    if (live > 1) parts.push(`${live} açık`);
    setStatus(parts.join(" · "));
  } else if (live > 0) {
    setStatus(`${live} oturum başka workspace'te açık`);
  } else {
    setStatus("Hazır");
  }
}

function unreadTabs() {
  return tabList().filter((tab) => tab.unread);
}

function updateDockBadge() {
  invoke("set_dock_badge", { count: unreadTabs().length }).catch(() => {});
}

function renderTaskBanner() {
  const banner = $("#task-banner");
  const unread = unreadTabs();
  if (!unread.length) {
    banner.hidden = true;
    return;
  }
  const latest =
    unread.find((tab) => tab.id === lastTaskTabId) || unread[unread.length - 1];
  $("#task-banner-text").textContent =
    unread.length === 1
      ? `${latest.workspaceName} · görev tamamlandı · ${relativeTime(latest.completedAt)}`
      : `${unread.length} görev tamamlandı · son: ${latest.workspaceName}`;
  banner.hidden = false;
}

function handleTaskDone(sessionId) {
  const tab = terminals.get(sessionId);
  if (tab) {
    tab.completedAt = Date.now();
    // Kullanıcı o an bu sekmede ve uygulama öndeyse banner'a gerek yok.
    if (!(document.hasFocus() && activeTabId === sessionId)) {
      tab.unread = true;
      lastTaskTabId = sessionId;
    }
  }
  log(
    `task done: ${sessionId} tab=${Boolean(tab)} unread=${unreadTabs().length} active=${
      activeTabId === sessionId
    } focus=${document.hasFocus()}`
  );
  renderTabs();
  renderTaskBanner();
  updateDockBadge();
}

function updateApplyButton() {
  const tab = activeTab();
  $("#apply-session").disabled = !(tab && !tab.ended);
}

async function applyToActiveSession() {
  const tab = activeTab();
  if (!tab || tab.ended) {
    setStatus("Açık bir oturum yok.");
    return;
  }

  const model = ($("#model-input").value || "").trim() || DEFAULT_MODEL;
  const thinkingChoice = $("#thinking-select").value || "auto";
  const { thinking, effort } = resolveThinkingChoice(thinkingChoice);
  const thinkingChanged = thinking !== (tab.thinking || "auto");
  const commands = [];
  if (model !== tab.model) commands.push(`/model ${model}`);
  if (effort !== tab.effort) commands.push(`/effort ${effort}`);
  if (commands.length === 0) {
    setStatus(
      thinkingChanged
        ? "Düşünme modu yalnızca yeni oturumda uygulanır."
        : "Model ve effort zaten aynı."
    );
    return;
  }

  try {
    for (let index = 0; index < commands.length; index += 1) {
      if (index > 0) {
        await new Promise((resolve) => setTimeout(resolve, 650));
      }
      await invoke("pty_write", { id: tab.id, data: `${commands[index]}\r` });
    }
    tab.model = model;
    tab.effort = effort;
    if (!thinkingChanged) tab.thinkingChoice = thinkingChoice;
    appState.lastModel = model;
    appState.lastEffort = effort;
    appState.lastThinking = thinkingChoice;
    scheduleSave();
    renderTabs();
    renderSessions();
    updateStatus();
    updateApplyButton();
    tab.terminal.focus();
    setStatus(
      `Aktif oturuma gönderildi: ${commands.join(" · ")}${
        thinkingChanged ? " · düşünme yeni oturumda" : ""
      }`
    );
  } catch (error) {
    setStatus(`Komut gönderilemedi: ${error}`);
  }
}

function renderTabs() {
  const bar = $("#tab-bar");
  const tabs = visibleTabs();
  bar.hidden = tabs.length === 0;
  bar.replaceChildren();

  for (const tab of tabs) {
    const item = document.createElement("div");
    item.className =
      "tab-item" +
      (tab.id === activeTabId ? " active" : "") +
      (tab.ended ? " ended" : "") +
      (tab.unread ? " completed" : "");
    item.setAttribute("role", "tab");
    item.setAttribute("aria-selected", tab.id === activeTabId ? "true" : "false");
    item.title = `${tab.workspaceName}\n${tab.model} · effort=${tab.effort} · thinking=${
      tab.thinking || DEFAULT_THINKING
    }${tab.resumeId ? `\nresume: ${tab.resumeId}` : ""}`;

    const main = document.createElement("button");
    main.type = "button";
    main.className = "tab-main";
    main.addEventListener("click", () => switchTab(tab.id));

    const dot = document.createElement("span");
    dot.className = "tab-dot";

    const label = document.createElement("span");
    label.className = "tab-label";
    label.textContent = `${tab.workspaceName} · ${shortModel(tab.model)}`;

    const effortBadge = document.createElement("span");
    effortBadge.className = "tab-effort";
    effortBadge.textContent = tab.effort;
    effortBadge.title = `Effort: ${tab.effort}`;

    main.append(dot, label, effortBadge);
    if (tab.unread) {
      const check = document.createElement("span");
      check.className = "tab-check";
      check.textContent = "✓";
      check.title = "Görev tamamlandı";
      main.append(check);
    }

    const close = document.createElement("button");
    close.type = "button";
    close.className = "tab-close";
    close.textContent = "×";
    close.title = "Oturumu kapat";
    close.setAttribute("aria-label", `${tab.workspaceName} oturumunu kapat`);
    close.addEventListener("click", (event) => {
      event.stopPropagation();
      closeTab(tab);
    });

    item.append(main, close);
    bar.append(item);
  }

  if (tabs.length > 0) {
    const add = document.createElement("button");
    add.type = "button";
    add.className = "tab-add";
    add.textContent = "+";
    add.title = "Yeni session";
    add.setAttribute("aria-label", "Yeni session");
    add.addEventListener("click", () => startSession());
    bar.append(add);
  }
}

async function switchTab(id, focus = true, switchWorkspace = true) {
  const tab = terminals.get(id);
  if (!tab) return;

  const workspace = selectedWorkspace();
  if (switchWorkspace && (!workspace || tab.workspacePath !== workspace.path)) {
    const target = appState.workspaces.find(
      (item) => item.path === tab.workspacePath
    );
    if (!target) return;
    await selectWorkspace(target.id, true, false);
  } else if (!switchWorkspace && (!workspace || tab.workspacePath !== workspace.path)) {
    return;
  }

  activeTabId = id;
  tab.lastFocusedAt = Date.now();
  if (tab.unread) tab.unread = false;
  for (const item of tabList()) {
    item.pane.classList.toggle("active", item.id === id);
  }
  $("#terminal-empty").classList.add("hidden");
  $("#model-input").value = tab.model;
  setThinkingChoice(
    tab.thinkingChoice || (tab.thinking === "off" ? "off" : tab.effort) || "auto"
  );
  renderTabs();
  renderSessions();
  renderTaskBanner();
  updateDockBadge();
  updateStatus();
  updateApplyButton();
  if (rightPanel === "processes") loadProcesses();
  requestAnimationFrame(() => {
    fitTerminal(tab);
    if (focus) tab.terminal.focus();
  });
}

function createTerminalTab(tab) {
  const pane = document.createElement("div");
  pane.className = "terminal-pane";
  pane.dataset.session = tab.id;
  $("#terminal-stack").append(pane);

  const terminal = new Terminal({
    fontFamily: '"SFMono-Regular", "SF Mono", Menlo, Consolas, monospace',
    fontSize: 12.5,
    lineHeight: 1.2,
    cursorBlink: true,
    cursorStyle: "bar",
    scrollback: 12000,
    allowProposedApi: true,
    theme: TERM_THEME,
  });
  const fitAddon = new FitAddon();
  terminal.loadAddon(fitAddon);
  terminal.open(pane);

  const isShiftEnter = (event) =>
    event.key === "Enter" &&
    event.shiftKey &&
    !event.altKey &&
    !event.ctrlKey &&
    !event.metaKey &&
    !event.isComposing;

  // xterm.js normally sends a plain CR for Shift+Enter, which Claude Code
  // treats as submit. ESC+CR is Claude Code's newline sequence.
  terminal.attachCustomKeyEventHandler((event) => {
    if (!isShiftEnter(event)) return true;
    event.preventDefault();
    if (event.type === "keydown" && !tab.ended) {
      invoke("pty_write", { id: tab.id, data: "\x1b\r" }).catch(() => {});
    }
    return false;
  });

  // Returning false from xterm's handler does not call preventDefault, so the
  // browser can still emit a stray keypress CR. Block it at the element.
  const blockShiftEnter = (event) => {
    if (isShiftEnter(event)) event.preventDefault();
  };
  pane.addEventListener("keydown", blockShiftEnter, true);
  pane.addEventListener("keypress", blockShiftEnter, true);

  // macOS bazı kaynaklarda NFD üretir; panoya NFC olarak yaz.
  pane.addEventListener("copy", (event) => {
    const selection = tab.terminal.getSelection();
    if (!selection || !event.clipboardData) return;
    event.clipboardData.setData("text/plain", selection.normalize("NFC"));
    event.preventDefault();
  });

  terminal.onData((data) => {
    if (!tab.ended) invoke("pty_write", { id: tab.id, data }).catch(() => {});
  });

  terminal.onResize(({ cols, rows }) => {
    if (!tab.ended) invoke("pty_resize", { id: tab.id, cols, rows }).catch(() => {});
  });

  pane.addEventListener("mousedown", () => terminal.focus());

  tab.terminal = terminal;
  tab.fitAddon = fitAddon;
  tab.pane = pane;
  tab.outputTail = "";
  tab.decoder = new TextDecoder();
}

function disposeTab(tab) {
  try {
    tab.terminal.dispose();
  } catch {
    /* zaten kapanmış */
  }
  tab.pane.remove();
  terminals.delete(tab.id);
  if (activeTabId === tab.id) activeTabId = null;
}

function printLaunchBanner(tab) {
  const suffix = tab.resumeId ? `  ·  resume ${tab.resumeId.slice(0, 8)}` : "";
  tab.terminal.writeln(
    `\x1b[38;5;28m▶ ${tab.workspaceName}\x1b[0m  \x1b[38;5;244m${tab.model}  ·  effort=${tab.effort}  ·  think=${tab.thinking}${suffix}\x1b[0m`
  );
  tab.terminal.writeln("\x1b[38;5;250m" + "─".repeat(72) + "\x1b[0m");
}

async function startSession(resumeId = null) {
  const workspace = selectedWorkspace();
  if (!workspace) {
    setStatus("Önce bir workspace seç.");
    return;
  }

  if (resumeId) {
    const live = liveTabForSession(resumeId);
    if (live) {
      switchTab(live.id);
      return;
    }
    const ended = tabList().find((tab) => tab.resumeId === resumeId && tab.ended);
    if (ended) disposeTab(ended);
  }

  const model = ($("#model-input").value || "").trim() || DEFAULT_MODEL;
  const thinkingChoice = $("#thinking-select").value || "auto";
  const { thinking, effort } = resolveThinkingChoice(thinkingChoice);

  appState.lastModel = model;
  appState.lastEffort = effort;
  appState.lastThinking = thinkingChoice;
  scheduleSave();

  const tab = {
    id: crypto.randomUUID(),
    workspacePath: workspace.path,
    workspaceName: workspace.name,
    model,
    effort,
    thinking,
    thinkingChoice,
    resumeId,
    ended: false,
    exitCode: null,
    startedAt: Date.now(),
  };

  createTerminalTab(tab);
  terminals.set(tab.id, tab);
  switchTab(tab.id);
  updateWorkspaceCounts();
  printLaunchBanner(tab);
  fitTerminal(tab);

  try {
    log(`pty spawn: model=${model} effort=${effort} thinking=${thinking} resume=${resumeId ? "yes" : "no"}`);
    await invoke("pty_spawn", {
      id: tab.id,
      workspace: workspace.path,
      model,
      effort,
      thinking,
      resume: resumeId,
      cols: tab.terminal.cols,
      rows: tab.terminal.rows,
    });
    log(`pty spawned: ${tab.id}`);
    updateStatus();
    setTimeout(() => loadSessions(), 2200);
    if (rightPanel === "processes") setTimeout(() => loadProcesses(), 500);
  } catch (error) {
    tab.ended = true;
    tab.exitCode = null;
    const message = String(error);
    log(`pty spawn failed: ${message}`);
    tab.terminal.writeln(`\r\n\x1b[31mBaşlatılamadı: ${message}\x1b[0m`);
    if (message.includes("EPERM") || message.includes("Klasör okunamıyor")) {
      showPermissionBanner();
    }
    renderTabs();
    updateWorkspaceCounts();
    updateStatus();
    updateApplyButton();
    setStatus("Claude Code başlatılamadı.");
  }
}

function resumeSession(session) {
  const live = liveTabForSession(session.id);
  if (live) {
    switchTab(live.id);
    return;
  }
  let choice = "auto";
  if (session.stats?.thinkingMode === "off") choice = "off";
  else if (session.effort) choice = session.effort;
  setThinkingChoice(choice);
  startSession(session.id);
}

async function closeTab(tab) {
  if (!tab.ended) {
    let confirmed = false;
    try {
      confirmed = await ask(
        `"${tab.workspaceName}" oturumu kapatılsın mı? Çalışan görev duracak.`,
        {
          title: "Claude Workspace",
          kind: "warning",
          okLabel: "Kapat",
          cancelLabel: "Vazgeç",
        }
      );
    } catch {
      confirmed = false;
    }
    if (!confirmed) return;
    try {
      await invoke("pty_kill", { id: tab.id });
    } catch {
      /* zaten kapanmış */
    }
  }

  const wasActive = activeTabId === tab.id;
  disposeTab(tab);

  if (wasActive) {
    const next =
      tabList()
        .filter((item) => item.workspacePath === tab.workspacePath)
        .pop() || null;
    if (next) {
      switchTab(next.id);
    } else {
      activeTabId = null;
      renderTabs();
      renderSessions();
      updateStatus();
      updateApplyButton();
      $("#terminal-empty-text").textContent =
        "Bu workspace'te açık oturum yok. Yeni session başlat veya başka workspace'e geç.";
      $("#terminal-empty").classList.remove("hidden");
      if (rightPanel === "processes") loadProcesses();
    }
  } else {
    renderTabs();
    renderSessions();
    updateStatus();
    updateApplyButton();
  }
  renderTaskBanner();
  updateDockBadge();
  updateWorkspaceCounts();
}

/* ── Events and boot ────────────────────────────────────── */

async function bindEvents() {
  $("#add-workspace").addEventListener("click", addWorkspace);
  $("#add-workspace-wide").addEventListener("click", addWorkspace);
  $("#new-session").addEventListener("click", () => startSession());
  $("#apply-session").addEventListener("click", applyToActiveSession);
  $("#refresh-panel").addEventListener("click", () => {
    if (rightPanel === "files") renderFileTree();
    else if (rightPanel === "processes") loadProcesses();
    else loadSessions();
  });

  $("#panel-tab-sessions").addEventListener("click", () => setPanel("sessions"));
  $("#panel-tab-files").addEventListener("click", () => setPanel("files"));
  $("#panel-tab-processes").addEventListener("click", () => setPanel("processes"));
  $("#permission-settings").addEventListener("click", () => {
    invoke("open_privacy_settings").catch((error) => {
      setStatus(`Gizlilik ayarları açılamadı: ${error}`);
    });
  });
  $("#permission-close").addEventListener("click", () => {
    $("#permission-banner").hidden = true;
  });

  $("#file-modal-close").addEventListener("click", closeFileModal);
  $("#file-modal").addEventListener("click", (event) => {
    if (event.target === $("#file-modal")) closeFileModal();
  });
  $("#task-banner-main").addEventListener("click", () => {
    const unread = unreadTabs();
    const tab = unread.find((item) => item.id === lastTaskTabId) || unread[0];
    if (tab) switchTab(tab.id);
  });
  $("#task-banner-close").addEventListener("click", () => {
    for (const tab of unreadTabs()) tab.unread = false;
    renderTabs();
    renderTaskBanner();
    updateDockBadge();
  });
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape") closeFileModal();
  });
  document.addEventListener("dragend", () => {
    document.querySelectorAll(".drop-target").forEach((element) => {
      element.classList.remove("drop-target");
    });
  });

  $("#model-input").addEventListener("change", async () => {
    const model = ($("#model-input").value || "").trim() || DEFAULT_MODEL;
    appState.lastModel = model;
    await loadModelThinking(model);
    const choice = $("#thinking-select").value || "auto";
    appState.lastThinking = choice;
    appState.lastEffort = resolveThinkingChoice(choice).effort;
    scheduleSave();
  });

  $("#thinking-select").addEventListener("change", () => {
    const choice = $("#thinking-select").value || "auto";
    appState.lastThinking = choice;
    appState.lastEffort = resolveThinkingChoice(choice).effort;
    scheduleSave();
  });

  document.addEventListener("keydown", (event) => {
    if (event.metaKey && event.key.toLowerCase() === "n") {
      event.preventDefault();
      startSession();
    }
    if (event.metaKey && event.key.toLowerCase() === "r") {
      event.preventDefault();
      loadSessions();
    }
    if (event.metaKey && /^[1-9]$/.test(event.key)) {
      const tab = visibleTabs()[Number(event.key) - 1];
      if (tab) {
        event.preventDefault();
        switchTab(tab.id);
      }
    }
  });

  await listen("task:done", (event) => {
    handleTaskDone(event.payload);
  });

  await listen("pty:data", (event) => {
    const tab = terminals.get(event.payload?.id);
    if (!tab || tab.ended) return;
    const bytes = Array.isArray(event.payload.data)
      ? new Uint8Array(event.payload.data)
      : event.payload.data;
    tab.terminal.write(bytes);
    try {
      const text = tab.decoder.decode(bytes, { stream: true });
      tab.outputTail = ((tab.outputTail || "") + text).slice(-8000);
      if (
        tab.outputTail.includes("EPERM") ||
        tab.outputTail.includes("Can't read the current directory")
      ) {
        showPermissionBanner(
          `${tab.workspaceName} klasörüne erişilemiyor (EPERM). macOS Gizlilik ve Güvenlik → Dosyalar ve Klasörler bölümünde Claude Workspace'e izin verin veya Tam Disk Erişimi'ne ekleyin.`
        );
      }
    } catch {
      /* decode edilemeyen çıktı */
    }
  });

  await listen("pty:exit", (event) => {
    const tab = terminals.get(event.payload?.id);
    if (!tab) return;
    const code = event.payload?.code;
    tab.ended = true;
    tab.exitCode = code ?? null;
    tab.terminal.writeln(
      `\r\n\x1b[38;5;244m— oturum kapandı${
        code === 0 || code == null ? "" : ` (kod ${code})`
      } —\x1b[0m`
    );
    renderTabs();
    updateWorkspaceCounts();
    updateStatus();
    updateApplyButton();
    setTimeout(() => loadSessions(), 800);
    if (rightPanel === "processes" && activeTabId === tab.id) {
      setTimeout(() => loadProcesses(), 200);
    }
  });

  const stack = $("#terminal-stack");
  const observer = new ResizeObserver(() => fitTerminal(activeTab()));
  observer.observe(stack);
  window.addEventListener("resize", () => fitTerminal(activeTab()));
}

async function boot() {
  log("boot: start");
  await bindEvents();
  log("boot: events bound");

  try {
    appState = normalizeState(await invoke("load_state"));
    log(`boot: state loaded (${appState.workspaces.length} workspaces)`);
  } catch (error) {
    log(`boot: state failed ${error}`);
    setStatus(`Ayarlar yüklenemedi: ${error}`);
  }

  renderWorkspaces();
  renderHeader();
  renderTabs();
  updateStatus();
  updateApplyButton();
  renderTaskBanner();
  updateDockBadge();

  const saved = appState.workspaces.find((workspace) => workspace.id === appState.lastWorkspaceId);
  if (saved) await selectWorkspace(saved.id, true);
  else if (appState.workspaces.length > 0) await selectWorkspace(appState.workspaces[0].id, true);
  else {
    renderSessions();
    setStatus("Başlamak için bir klasör ekle.");
  }

  await loadModels();
  setThinkingChoice(appState.lastThinking || "auto");
  appState.lastEffort = resolveThinkingChoice($("#thinking-select").value).effort;
  fitTerminal(activeTab());
  log("boot: done");

  try {
    if (await invoke("smoke_mode")) {
      log("smoke: launching session 1");
      setTimeout(() => startSession(), 800);
      setTimeout(async () => {
        const other = appState.workspaces.find((workspace) => workspace.id !== selectedId);
        if (other) await selectWorkspace(other.id);
        log("smoke: launching session 2 in another workspace");
        startSession();
      }, 1900);
      setTimeout(() => {
        log("smoke: opening files panel");
        setPanel("files");
      }, 3200);
      setTimeout(() => {
        log("smoke: opening processes panel");
        setPanel("processes");
      }, 4200);
      setTimeout(async () => {
        for (const workspace of appState.workspaces) {
          await selectWorkspace(workspace.id);
          await new Promise((resolve) => setTimeout(resolve, 300));
          log(
            `smoke: workspace=${workspace.name} visible=${visibleTabs().length} live=${workspaceLiveCount(
              workspace.path
            )} active=${activeTab()?.workspaceName || "none"}`
          );
        }
      }, 5000);
    }
  } catch (error) {
    log(`smoke check failed: ${error}`);
  }

  setInterval(() => {
    if (!document.hidden) {
      loadSessions();
      renderTaskBanner();
    }
  }, 20000);

  setInterval(() => {
    if (!document.hidden && rightPanel === "processes") loadProcesses();
  }, 2000);
}

boot().catch((error) => {
  log(`boot: fatal ${error}`);
  setStatus(`Uygulama başlatılamadı: ${error}`);
});
