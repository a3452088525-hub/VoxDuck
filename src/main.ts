import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { escapeHtml, syncTheme } from "./shared";
import type {
  AppConfig,
  AudioOutputDevice,
  DuckAction,
  DuckPair,
  EngineSnapshot,
  SoundboardConfig,
  SoundboardStatePayload,
  SourceChannel,
} from "./types";

const appWindow = getCurrentWindow();

function $<T extends Element = HTMLElement>(id: string): T {
  return document.getElementById(id) as unknown as T;
}

const icon = (name: string) => `<svg class="ico"><use href="#i-${name}" /></svg>`;

const windowFrame = $("windowFrame");
const patchbay = $("patchbay");
const sourcesCol = $("sourcesCol");
const micSourceList = $("micSourceList");
const speakerSourceList = $("speakerSourceList");
const soundboardView = $("soundboardView");

let snap: EngineSnapshot | null = null;
/** Source whose targets are being picked; it stays on the canvas even before its first pair. */
let selectedSource: string | null = null;
let selectedChannel: SourceChannel = "mic";
let isSliderBusy = false;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

let toastTimer = 0;
function toast(message: string) {
  const el = $("toast");
  el.textContent = message;
  el.classList.add("show");
  clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => el.classList.remove("show"), 3200);
}

/** Run an engine command and render the snapshot it returns; surface failures. */
async function engine(cmd: string, args?: Record<string, unknown>): Promise<boolean> {
  try {
    applySnapshot(await invoke<EngineSnapshot>(cmd, args));
    return true;
  } catch (err) {
    toast(String(err));
    return false;
  }
}

async function soundboard(cmd: string, args?: Record<string, unknown>): Promise<boolean> {
  try {
    renderSoundboard(await invoke<SoundboardStatePayload>(cmd, args));
    return true;
  } catch (err) {
    toast(String(err));
    return false;
  }
}

/** Replace innerHTML only when it changed, so clicks and hover survive the 360ms state ticks. */
const htmlCache = new WeakMap<Element, string>();
function setHtml(el: Element, html: string): boolean {
  if (htmlCache.get(el) === html) return false;
  htmlCache.set(el, html);
  el.innerHTML = html;
  return true;
}

function paintRange(el: HTMLInputElement) {
  const min = Number(el.min);
  el.style.setProperty("--f", String((Number(el.value) - min) / (Number(el.max) - min)));
}

function setRange(el: HTMLInputElement, value: number) {
  el.value = String(value);
  paintRange(el);
}

document.querySelectorAll<HTMLInputElement>('input[type="range"]').forEach((el) => {
  paintRange(el);
  el.addEventListener("input", () => paintRange(el));
});

const FRIENDLY_MAP: Record<string, string> = {
  "*": "任意语音通话",
  "oopz.exe": "Oopz",
  "kook.exe": "KOOK",
  "discord.exe": "Discord",
  "wechat.exe": "微信",
  "weixin.exe": "微信",
  "qq.exe": "QQ",
  "wemeetapp.exe": "腾讯会议",
  "teams.exe": "Microsoft Teams",
  "ms-teams.exe": "Microsoft Teams",
  "zoom.exe": "Zoom",
  "cloudmusic.exe": "网易云音乐",
  "qqmusic.exe": "QQ音乐",
  "spotify.exe": "Spotify",
  "msedge.exe": "Microsoft Edge",
  "chrome.exe": "Google Chrome",
  "firefox.exe": "Firefox",
  "potplayermini64.exe": "PotPlayer",
  "vlc.exe": "VLC",
  "bilibili.exe": "哔哩哔哩",
  "mixline.exe": "MIXLINE",
};

function labelOf(proc: string): string {
  return FRIENDLY_MAP[proc.toLowerCase()] ?? proc.replace(/\.exe$/i, "");
}

const ICON_RULES: [RegExp, string][] = [
  [/^\*$/, "any"],
  [/^(oopz|kook|discord|wechat|weixin|qq|wemeetapp|teams|ms-teams|zoom)\.exe$/, "headset"],
  [/music|spotify|foobar|aimp/, "music"],
  [/^(msedge|chrome|firefox|brave|opera)\.exe$/, "globe"],
  [/potplayer|vlc|mpv|bilibili|video|player/, "film"],
];

function iconOf(proc: string, fallback: string): string {
  return icon(ICON_RULES.find(([re]) => re.test(proc))?.[1] ?? fallback);
}

// ---------------------------------------------------------------------------
// Titlebar & window
// ---------------------------------------------------------------------------

$("dragBar").addEventListener("mousedown", (e) => {
  // Starting a native drag swallows the click, so leave the controls alone
  if (e.button === 0 && !(e.target as Element).closest("button")) {
    appWindow.startDragging();
  }
});

let collapsing = false;
let blankCollapseTimer: number | null = null;

function cancelBlankCollapse() {
  if (blankCollapseTimer !== null) {
    window.clearTimeout(blankCollapseTimer);
    blankCollapseTimer = null;
  }
}

function isMainBusy(): boolean {
  const active = document.activeElement;
  const typing = active instanceof HTMLInputElement && (active.type === "text" || active.type === "search");
  return (
    recording ||
    isSliderBusy ||
    typing ||
    drawerKind === "settings" ||
    drawerKind === "source-mic" ||
    drawerKind === "source-speaker" ||
    drawerKind === "output" ||
    drawerKind === "monitor" ||
    drawerKind === "mic-mix"
  );
}

function syncMainBusy() {
  invoke("set_main_busy", { busy: isMainBusy() }).catch(() => {});
}

function scheduleBlankCollapse() {
  if (blankCollapseTimer !== null || collapsing || isMainBusy()) return;
  if (!snap?.config.show_pill) return;
  blankCollapseTimer = window.setTimeout(() => {
    blankCollapseTimer = null;
    if (!collapsing && !isMainBusy() && snap?.config.show_pill) {
      collapseBackToOrb();
    }
  }, 3000);
}

async function collapseBackToOrb() {
  if (collapsing) return;
  cancelBlankCollapse();
  collapsing = true;
  windowFrame.classList.add("morph-leaving");
  await new Promise((r) => setTimeout(r, 120));
  try {
    await invoke("collapse_to_orb");
  } catch (err) {
    console.error("collapse_to_orb failed:", err);
    try {
      await appWindow.hide();
    } catch {
      /* ignore */
    }
  } finally {
    windowFrame.classList.remove("morph-leaving");
    collapsing = false;
    setDrawer(null);
    syncMainBusy();
  }
}

// Track mouse over blank canvas space inside main window: retract after 3s idle on blank space
document.addEventListener("mousemove", (e) => {
  const el = e.target as Element | null;
  const overInteractive = Boolean(
    el?.closest(".source-card, .col-add, .drawer.open, .titlebar, .sb-side, .sb-panel")
  );
  if (overInteractive || isMainBusy()) {
    cancelBlankCollapse();
  } else {
    scheduleBlankCollapse();
  }
});
document.addEventListener("mouseleave", () => {
  scheduleBlankCollapse();
});
document.addEventListener("focusin", syncMainBusy);
document.addEventListener("focusout", () => setTimeout(syncMainBusy, 20));

$("btnCollapse").addEventListener("click", collapseBackToOrb);

document.addEventListener("keydown", (e) => {
  if (e.key !== "Escape" || e.isComposing) return;
  const focused = document.activeElement;
  if (drawerKind) {
    setDrawer(null);
  } else if (focused instanceof HTMLInputElement && focused.type === "text") {
    focused.blur();
  } else {
    collapseBackToOrb();
  }
});

$("btnTest").addEventListener("click", () => engine("toggle_manual_test"));
$("btnMaster").addEventListener("click", () => engine("toggle_enabled"));

const viewSwitch = $("viewSwitch");
viewSwitch.addEventListener("click", (e) => {
  const btn = (e.target as Element).closest<HTMLButtonElement>("button[data-view]");
  if (!btn) return;
  const isSb = btn.dataset.view === "soundboard";
  viewSwitch.dataset.active = btn.dataset.view!;
  viewSwitch.querySelectorAll("button").forEach((b) => b.classList.toggle("active", b === btn));
  setDrawer(null);
  patchbay.classList.toggle("hidden", isSb);
  soundboardView.classList.toggle("hidden", !isSb);
});

// ---------------------------------------------------------------------------
// Drawers: settings, plus one searchable picker shared by apps and devices
// ---------------------------------------------------------------------------

type PickerKind = "target" | "source-mic" | "source-speaker" | "output" | "monitor" | "mic-mix";

interface PickRow {
  id: string;
  name: string;
  icon: string;
  sub?: string;
  badges?: string;
  keywords?: string;
  checked?: boolean;
  pair?: DuckPair;
}

interface PickGroup {
  title: string;
  rows: PickRow[];
}

const COMMON_SOURCES = [
  "*",
  "oopz.exe",
  "kook.exe",
  "discord.exe",
  "weixin.exe",
  "qq.exe",
  "wemeetapp.exe",
  "ms-teams.exe",
  "zoom.exe",
];
const COMMON_TARGETS = [
  "cloudmusic.exe",
  "qqmusic.exe",
  "spotify.exe",
  "chrome.exe",
  "msedge.exe",
  "firefox.exe",
  "potplayermini64.exe",
  "vlc.exe",
  "bilibili.exe",
];
/** Prefix of the "add what I typed" row; ':' can never occur in a process name. */
const CUSTOM = "new:";

const drawerPicker = $("drawerPicker");
const drawerSettings = $("drawerSettings");
const scrim = $("scrim");
const btnSettings = $("btnSettings");
const pickSearch = $<HTMLInputElement>("pickSearch");
const pickList = $("pickList");

let drawerKind: PickerKind | "settings" | null = null;
let pickActive: string | null = null;
let pickIds: string[] = [];
/** App -> was it live when first listed. Fixed while a drawer is open so rows never move under the cursor. */
const listedApps = new Map<string, boolean>();

function setDrawer(kind: typeof drawerKind, source: string | null = null, channel: SourceChannel = selectedChannel) {
  drawerKind = kind;
  selectedSource = source;
  selectedChannel = channel;

  const picking = kind !== null && kind !== "settings";
  for (const [el, open] of [
    [drawerPicker, picking],
    [drawerSettings, kind === "settings"],
  ] as const) {
    el.classList.toggle("open", open);
    el.inert = !open;
  }
  // The pairing drawer leaves the canvas live, so another source can be clicked straight away
  scrim.classList.toggle("on", kind !== null && kind !== "target");
  btnSettings.classList.toggle("active", kind === "settings");
  btnSettings.setAttribute("aria-expanded", String(kind === "settings"));
  $("cardOutput").classList.toggle("selected", kind === "output");
  $("cardMonitor").classList.toggle("selected", kind === "monitor");
  $("cardMicMix").classList.toggle("selected", kind === "mic-mix");

  if (kind === null) {
    hoverPinnedByClick = false;
  }
  if (picking) {
    listedApps.clear();
    pickActive = null;
    pickSearch.value = "";
    pickSearch.placeholder =
      kind === "output" || kind === "monitor" || kind === "mic-mix" ? "搜索设备" : "搜索应用或输入 .exe";
    renderPicker();
    pickList.scrollTop = 0;
    if (hoverPinnedByClick || kind !== "target") {
      pickSearch.focus({ preventScroll: true });
    }
  }
  renderNodes();
  syncMainBusy();
}

const openTargets = (source: string, channel: SourceChannel) => setDrawer("target", source, channel);

function normalizeProc(name: string): string {
  if (!name || /[:*?<>|]/.test(name)) return "";
  return name.endsWith(".exe") ? name : `${name}.exe`;
}

function groupApps(procs: string[], live: Set<string>, titles: [string, string], row: (p: string) => PickRow) {
  for (const p of procs) if (!listedApps.has(p)) listedApps.set(p, live.has(p));
  return [true, false].map((isLive, i) => ({
    title: titles[i],
    rows: [...listedApps].filter(([, l]) => l === isLive).map(([p]) => row(p)),
  }));
}

function sourceGroups(s: EngineSnapshot, channel: SourceChannel): PickGroup[] {
  if (channel === "mic") {
    const ignored = new Set(s.config.ignored_capture_apps.map((p) => p.toLowerCase()));
    const live = new Set(s.active_call_apps.map((a) => a.process_name.toLowerCase()));
    const procs = uniqueOrder([...live, ...COMMON_SOURCES, ...s.config.pinned_sources]);
    return groupApps(procs.filter((p) => !ignored.has(p)), live, ["占麦中", "通话软件"], (proc) => ({
      id: proc,
      name: proc === "*" ? "任意麦克风通话" : labelOf(proc),
      sub: proc === "*" ? "任意软件占用麦克风时触发" : proc,
      icon: proc === "*" ? icon("any") : icon("mic"),
      badges: live.has(proc) ? `<span class="live-dot" title="占麦中"></span>` : "",
    }));
  }

  const playback = new Map(s.playback_apps.map((a) => [a.process_name.toLowerCase(), a]));
  const live = new Set(s.active_speaker_apps.map((p) => p.toLowerCase()));
  const procs = uniqueOrder([
    ...live,
    ...COMMON_SOURCES,
    ...s.config.pinned_speaker_sources,
    ...playback.keys(),
  ]);
  return groupApps(procs, live, ["发声中", "通话与应用"], (proc) => ({
    id: proc,
    name: proc === "*" ? "任意语音出声" : labelOf(proc),
    sub: proc === "*" ? "任意语音软件耳机出声时触发" : proc,
    icon: proc === "*" ? icon("any") : icon("headphones"),
    keywords: playback.get(proc)?.display_name,
    badges: live.has(proc) ? `<span class="live-dot" title="出声中"></span>` : "",
  }));
}

function targetGroups(s: EngineSnapshot, source: string, channel: SourceChannel): PickGroup[] {
  const hidden = new Set([...s.config.ignored_capture_apps, ...s.active_call_apps.map((a) => a.process_name)].map((p) => p.toLowerCase()));
  const playback = new Map(s.playback_apps.map((a) => [a.process_name.toLowerCase(), a]));
  const ducked = new Map(s.ducked_apps.map((d) => [d.process_name.toLowerCase(), d]));
  const live = new Set([...playback].filter(([, a]) => a.active).map(([p]) => p));
  const linked = new Map(
    s.config.pairs
      .filter((p) => p.source_channel === channel && p.source_process.toLowerCase() === source)
      .map((p) => [p.target_process.toLowerCase(), p])
  );
  const procs = uniqueOrder([
    ...linked.keys(),
    ...[...playback.keys()].filter((p) => !hidden.has(p)),
    ...s.config.pinned_targets,
    ...COMMON_TARGETS,
  ]).filter((p) => p !== "*" && p !== source);
  return groupApps(procs, live, ["发声中", "其他应用"], (proc) => {
    const pair = linked.get(proc);
    const duck = ducked.get(proc);
    const app = playback.get(proc);
    let badges = live.has(proc) ? `<span class="live-dot" title="发声中"></span>` : "";
    if (duck) {
      badges += `<span class="tag ducked">${duck.muted ? "静音" : `${Math.round(duck.current_volume * 100)}%`}</span>`;
    } else if (app) {
      badges += `<span class="node-vol">${app.muted ? "静音" : `${Math.round(app.volume * 100)}%`}</span>`;
    }
    return {
      id: proc,
      name: labelOf(proc),
      sub: proc,
      icon: iconOf(proc, "app"),
      keywords: app?.display_name,
      badges,
      checked: pair?.enabled ?? false,
      pair: pair?.enabled ? pair : undefined,
    };
  });
}

function deviceBadges(d: AudioOutputDevice | undefined): string {
  if (!d) return `<span class="tag warn">未连接</span>`;
  return (
    (d.is_virtual ? `<span class="tag virtual">虚拟声卡</span>` : "") +
    (d.is_default ? `<span class="tag">默认</span>` : "")
  );
}

function deviceGroups(s: SoundboardStatePayload, current: string): PickGroup[] {
  const row = (name: string, d?: AudioOutputDevice): PickRow => {
    // "CABLE Input (VB-Audio Virtual Cable)" -> endpoint name + hardware name
    const [, main, hardware] = /^(.+?)\s*\((.+)\)$/.exec(name) ?? [, name, undefined];
    return {
      id: name,
      name: main!,
      sub: hardware,
      icon: icon(d?.is_virtual ? "cable" : "speaker"),
      badges: deviceBadges(d),
      keywords: `${name} ${d?.is_virtual ? "虚拟声卡" : ""} ${d?.is_default ? "默认" : ""}`,
      checked: name === current,
    };
  };
  const top: PickRow[] = [{ id: "", name: "跟随系统默认", icon: icon("speaker"), checked: current === "" }];
  if (current && !s.devices.some((d) => d.name === current)) top.push(row(current));
  const group = (title: string, isVirtual: boolean) => ({
    title,
    rows: s.devices.filter((d) => d.is_virtual === isVirtual).map((d) => row(d.name, d)),
  });
  return [{ title: "", rows: top }, group("虚拟声卡", true), group("扬声器与耳机", false)];
}

function inputDeviceGroups(s: SoundboardStatePayload, current: string): PickGroup[] {
  const row = (name: string, d?: AudioOutputDevice): PickRow => {
    const [, main, hardware] = /^(.+?)\s*\((.+)\)$/.exec(name) ?? [, name, undefined];
    return {
      id: name,
      name: main!,
      sub: hardware,
      icon: icon(d?.is_virtual ? "cable" : "mic"),
      badges: deviceBadges(d),
      keywords: `${name} ${d?.is_virtual ? "虚拟" : "麦克风"} ${d?.is_default ? "默认" : ""}`,
      checked: name === current,
    };
  };
  const top: PickRow[] = [{ id: "", name: "跟随系统默认麦克风", icon: icon("mic"), checked: current === "" }];
  const group = (title: string, isVirtual: boolean) => ({
    title,
    rows: s.input_devices.filter((d) => d.is_virtual === isVirtual).map((d) => row(d.name, d)),
  });
  return [{ title: "", rows: top }, group("物理麦克风（推荐）", false), group("虚拟输入设备", true)];
}

function renderPicker() {
  if (!snap || !sbState || drawerKind === null || drawerKind === "settings") return;

  let title: string;
  let groups: PickGroup[];
  const isSourcePick = drawerKind === "source-mic" || drawerKind === "source-speaker";
  const isApp = drawerKind === "target" || isSourcePick;
  if (drawerKind === "target") {
    const source = selectedSource!;
    if (selectedChannel === "mic") {
      title = source === "*" ? "任意麦克风触发时压低" : `${labelOf(source)} · 麦克风触发时压低`;
    } else {
      title = source === "*" ? "任意语音出声时压低" : `${labelOf(source)} · 耳机出声时压低`;
    }
    groups = targetGroups(snap, source, selectedChannel);
  } else if (drawerKind === "source-mic") {
    title = "选择麦克风来源";
    groups = sourceGroups(snap, "mic");
  } else if (drawerKind === "source-speaker") {
    title = "选择耳机来源";
    groups = sourceGroups(snap, "speaker");
  } else if (drawerKind === "output") {
    title = "主输出设备";
    groups = deviceGroups(sbState, sbState.config.output_device);
  } else if (drawerKind === "mic-mix") {
    title = "选择要混入的真实麦克风";
    groups = inputDeviceGroups(sbState, sbState.config.mic_mixer.input_device);
  } else {
    title = "本地监听设备";
    groups = deviceGroups(sbState, sbState.config.monitor_device);
  }
  $("pickTitle").textContent = title;

  let query = pickSearch.value.trim().toLowerCase();
  if (isApp) query = query.replace(/"/g, "").split(/[\\/]/).pop()!.trim(); // accept a pasted full path
  groups = groups
    .map((g) => ({
      ...g,
      rows: g.rows.filter((r) => `${r.name} ${r.sub ?? ""} ${r.keywords ?? ""}`.toLowerCase().includes(query)),
    }))
    .filter((g) => g.rows.length > 0);

  const matches = groups.flatMap((g) => g.rows);
  const typed = isApp ? normalizeProc(query) : "";
  const exact = matches.find((r) => r.id === typed);
  let custom: PickRow | undefined;
  if (typed && !exact && !(drawerKind === "target" && typed === selectedSource)) {
    custom = { id: CUSTOM + typed, name: `添加 ${typed}`, icon: icon("plus") };
    groups.push({ title: "", rows: [custom] });
  }

  pickIds = groups.flatMap((g) => g.rows.map((r) => r.id));
  if (pickActive === null || !pickIds.includes(pickActive)) {
    // A typed ".exe" means that exact process, not the first partial match
    const preferred = exact ?? (query.endsWith(".exe") ? custom : undefined) ?? matches[0] ?? custom;
    pickActive = query ? (preferred?.id ?? null) : null;
  }

  const rowHtml = (r: PickRow) => {
    const pair = drawerKind === "target" ? r.pair : undefined;
    const isMute = pair?.action === "mute";
    const pct = pair ? Math.max(5, Math.min(80, Math.round((pair.target_volume || 0.2) * 100))) : 20;
    const f = ((pct - 5) / 75).toFixed(4);
    const btn = `
      <button class="${cx("pick-row", r.checked && "checked", r.id === pickActive && "active")}" data-id="${escapeHtml(r.id)}"
        role="option" aria-selected="${Boolean(r.checked)}" tabindex="-1" title="${escapeHtml(isApp ? r.name : r.id || r.name)}">
        <span class="node-icon">${r.icon}</span>
        <span class="node-body">
          <span class="node-name">${escapeHtml(r.name)}</span>
          ${r.sub ? `<span class="node-sub">${escapeHtml(r.sub)}</span>` : ""}
        </span>
        ${r.badges ?? ""}
        ${isSourcePick ? `<svg class="ico chev"><use href="#i-chev" /></svg>` : `<span class="check">${icon("check")}</span>`}
      </button>`;
    if (!pair) return btn;
    return `
      <div class="pick-item checked" data-target="${escapeHtml(r.id)}">
        ${btn}
        <div class="pick-inline-ctrl">
          <button class="${cx("mini-chip", !isMute && "on")}" data-act="duck" type="button">压低</button>
          <button class="${cx("mini-chip mute", isMute && "on")}" data-act="mute" type="button">静音</button>
          ${
            isMute
              ? `<span class="mini-pct">已静音</span>`
              : `<input class="mini-vol" type="range" min="5" max="80" step="5" value="${pct}" style="--f: ${f}" aria-label="压低目标音量" /><span class="mini-pct">${pct}%</span>`
          }
        </div>
      </div>`;
  };
  setHtml(
    pickList,
    groups
      .map((g) => (g.title ? `<div class="pick-title">${g.title}</div>` : "") + g.rows.map(rowHtml).join(""))
      .join("") || `<div class="empty">没有匹配项</div>`
  );
}

async function activateRow(id: string) {
  const proc = id.startsWith(CUSTOM) ? id.slice(CUSTOM.length) : id;
  if (drawerKind === "target") {
    togglePair(selectedChannel, selectedSource!, proc);
  } else if (drawerKind === "source-mic" || drawerKind === "source-speaker") {
    const ch: SourceChannel = drawerKind === "source-speaker" ? "speaker" : "mic";
    if (!(await engine("add_pinned_node", { side: ch, processName: proc }))) return;
    hoverPinnedByClick = true;
    openTargets(proc, ch);
  } else if (drawerKind === "output") {
    patchSoundboardConfig({ output_device: id });
    setDrawer(null);
  } else if (drawerKind === "monitor") {
    patchSoundboardConfig({ monitor_device: id, monitor_enabled: true });
    setDrawer(null);
  } else if (drawerKind === "mic-mix") {
    patchSoundboardConfig({
      mic_mixer: { ...sbState!.config.mic_mixer, input_device: id, enabled: true },
    });
    setDrawer(null);
  }
}

pickSearch.addEventListener("input", () => {
  pickActive = null;
  renderPicker();
  pickList.scrollTop = 0;
});

pickSearch.addEventListener("keydown", (e) => {
  if (e.isComposing) return; // Enter and arrows belong to the IME candidate window
  if (e.key === "Enter") {
    e.preventDefault();
    if (!e.repeat && pickActive !== null) activateRow(pickActive);
  } else if ((e.key === "ArrowDown" || e.key === "ArrowUp") && pickIds.length > 0) {
    e.preventDefault();
    const at = pickActive === null ? -1 : pickIds.indexOf(pickActive);
    const next = e.key === "ArrowDown" ? at + 1 : Math.max(at, 0) - 1;
    pickActive = pickIds[(next + pickIds.length) % pickIds.length];
    renderPicker();
    pickList.querySelector(".pick-row.active")?.scrollIntoView({ block: "nearest" });
  }
});

// Keep the caret in the search box while rows are clicked
pickList.addEventListener("mousedown", (e) => {
  if ((e.target as Element).closest(".pick-row")) e.preventDefault();
});
pickList.addEventListener("pointerdown", (e) => {
  if ((e.target as Element).closest(".mini-vol")) isSliderBusy = true;
});
window.addEventListener("pointerup", () => {
  if (isSliderBusy) isSliderBusy = false;
});
window.addEventListener("pointercancel", () => {
  if (isSliderBusy) isSliderBusy = false;
});
pickList.addEventListener("click", (e) => {
  const chip = (e.target as Element).closest<HTMLButtonElement>(".mini-chip");
  if (chip && selectedSource) {
    const item = chip.closest<HTMLElement>(".pick-item");
    const target = item?.dataset.target;
    if (!target) return;
    const existing = findPair(selectedChannel, selectedSource, target);
    const action: DuckAction = chip.dataset.act === "mute" ? "mute" : "duck";
    const vol = action === "mute" ? 0 : existing?.target_volume || 0.2;
    updatePairSettings(selectedChannel, selectedSource, target, action, vol);
    return;
  }
  const row = (e.target as Element).closest<HTMLElement>(".pick-row");
  if (row) activateRow(row.dataset.id!);
});
pickList.addEventListener("input", (e) => {
  const input = (e.target as Element).closest<HTMLInputElement>(".mini-vol");
  if (!input) return;
  paintRange(input);
  const pctEl = input.parentElement?.querySelector(".mini-pct");
  if (pctEl) pctEl.textContent = `${input.value}%`;
});
pickList.addEventListener("change", (e) => {
  const input = (e.target as Element).closest<HTMLInputElement>(".mini-vol");
  if (!input || !selectedSource) return;
  const target = input.closest<HTMLElement>(".pick-item")?.dataset.target;
  if (!target) return;
  isSliderBusy = false;
  updatePairSettings(selectedChannel, selectedSource, target, "duck", Number(input.value) / 100);
});

scrim.addEventListener("click", () => setDrawer(null));
document
  .querySelectorAll("[data-close-drawer]")
  .forEach((btn) => btn.addEventListener("click", () => setDrawer(null)));
btnSettings.addEventListener("click", () => setDrawer(drawerKind === "settings" ? null : "settings"));

$("btnAddMicSource").addEventListener("click", () => setDrawer("source-mic", null, "mic"));
$("btnAddSpeakerSource").addEventListener("click", () => setDrawer("source-speaker", null, "speaker"));

// Hover over any source card (Mic or Headphone) to smoothly slide out the right media picker drawer
let hoverOpenTimer: number | null = null;
let hoverCloseTimer: number | null = null;
let hoverPinnedByClick = false;

function clearHoverTimers() {
  if (hoverOpenTimer !== null) {
    window.clearTimeout(hoverOpenTimer);
    hoverOpenTimer = null;
  }
  if (hoverCloseTimer !== null) {
    window.clearTimeout(hoverCloseTimer);
    hoverCloseTimer = null;
  }
}

function scheduleHoverClose() {
  if (hoverPinnedByClick || drawerKind !== "target") return;
  if (pickSearch.value.trim().length > 0) return;
  if (hoverCloseTimer !== null) window.clearTimeout(hoverCloseTimer);
  hoverCloseTimer = window.setTimeout(() => {
    hoverCloseTimer = null;
    if (
      !hoverPinnedByClick &&
      drawerKind === "target" &&
      !sourcesCol.matches(":hover") &&
      !drawerPicker.matches(":hover") &&
      pickSearch.value.trim().length === 0
    ) {
      setDrawer(null);
    }
  }, 420);
}

sourcesCol.addEventListener("mouseover", (e) => {
  const card = (e.target as Element).closest<HTMLElement>(".source-card");
  if (!card || drawerKind === "settings") return;
  const proc = card.dataset.proc;
  const ch = (card.dataset.channel as SourceChannel) || "mic";
  if (!proc) return;
  if (hoverCloseTimer !== null) {
    window.clearTimeout(hoverCloseTimer);
    hoverCloseTimer = null;
  }
  if (drawerKind === "target" && selectedSource === proc && selectedChannel === ch) return;
  if (hoverOpenTimer !== null) window.clearTimeout(hoverOpenTimer);
  const delay = drawerKind === "target" ? 60 : 120;
  hoverOpenTimer = window.setTimeout(() => {
    hoverOpenTimer = null;
    if (drawerKind !== "settings") {
      hoverPinnedByClick = false;
      openTargets(proc, ch);
    }
  }, delay);
});

sourcesCol.addEventListener("mouseleave", () => {
  if (hoverOpenTimer !== null) {
    window.clearTimeout(hoverOpenTimer);
    hoverOpenTimer = null;
  }
  scheduleHoverClose();
});

drawerPicker.addEventListener("mouseenter", () => {
  if (hoverCloseTimer !== null) {
    window.clearTimeout(hoverCloseTimer);
    hoverCloseTimer = null;
  }
});

drawerPicker.addEventListener("mouseleave", () => {
  scheduleHoverClose();
});

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

const chkGlass = $<HTMLInputElement>("chkGlass");
const chkPill = $<HTMLInputElement>("chkPill");
const chkAutoDock = $<HTMLInputElement>("chkAutoDock");
const rangeFade = $<HTMLInputElement>("rangeFade");
const valFade = $("valFade");
const rangeDelay = $<HTMLInputElement>("rangeDelay");
const valDelay = $("valDelay");

const fmtFade = (ms: number) => `${ms}ms`;
const fmtDelay = (ms: number) => `${(ms / 1000).toFixed(1)}s`;

function patchConfig(patch: Partial<AppConfig>) {
  if (!snap) return;
  // The snapshot can lag behind a soundboard edit made a moment ago; never write that part back stale
  const soundboard = sbState?.config ?? snap.config.soundboard;
  const config: AppConfig = { ...snap.config, soundboard, ...patch };
  engine("update_config", { config });
}

chkGlass.addEventListener("change", () => engine("toggle_clear_glass"));
chkPill.addEventListener("change", () => engine("toggle_pill_window", { visible: chkPill.checked }));
chkAutoDock.addEventListener("change", () => patchConfig({ pill_auto_dock: chkAutoDock.checked }));

for (const el of [rangeFade, rangeDelay]) {
  el.addEventListener("pointerdown", () => (isSliderBusy = true));
  el.addEventListener("pointerup", () => (isSliderBusy = false));
  el.addEventListener("pointercancel", () => (isSliderBusy = false));
}
rangeFade.addEventListener("input", () => (valFade.textContent = fmtFade(Number(rangeFade.value))));
rangeFade.addEventListener("change", () => patchConfig({ fade_duration_ms: Number(rangeFade.value) }));
rangeDelay.addEventListener("input", () => (valDelay.textContent = fmtDelay(Number(rangeDelay.value))));
rangeDelay.addEventListener("change", () => patchConfig({ restore_delay_ms: Number(rangeDelay.value) }));

$("ignoreGroup").addEventListener("click", (e) => {
  const btn = (e.target as Element).closest<HTMLButtonElement>("button[data-proc]");
  if (btn) engine("toggle_ignore_capture_app", { processName: btn.dataset.proc! });
});

function renderIgnoreList(s: EngineSnapshot) {
  setHtml(
    $("liveCaptures"),
    [...s.active_call_apps, ...s.ignored_capture_apps_live]
      .map(
        (c) => `
        <div class="capture-row" title="${escapeHtml(c.process_name)}">
          <span class="node-name">${escapeHtml(c.display_name)}</span>
          <button class="btn glass" data-proc="${escapeHtml(c.process_name)}">${c.ignored ? "取消忽略" : "忽略"}</button>
        </div>`
      )
      .join("")
  );
  $("ignoredCount").textContent = String(s.config.ignored_capture_apps.length);
  setHtml(
    $("ignoredChips"),
    s.config.ignored_capture_apps
      .map(
        (p) =>
          `<span class="chip"><span>${escapeHtml(p)}</span><button class="ghost-x" data-proc="${escapeHtml(p)}" title="移出名单" aria-label="移出名单">${icon("close")}</button></span>`
      )
      .join("")
  );
}

// ---------------------------------------------------------------------------
// Pairing: hover or click a source card to pick & tune targets in the drawer
// ---------------------------------------------------------------------------

function findPair(channel: SourceChannel, source: string, target: string): DuckPair | undefined {
  return snap?.config.pairs.find(
    (p) =>
      p.source_channel === channel &&
      p.source_process.toLowerCase() === source &&
      p.target_process.toLowerCase() === target
  );
}

function updatePairSettings(
  channel: SourceChannel,
  source: string,
  target: string,
  action: DuckAction,
  targetVolume: number
) {
  engine("upsert_pair", {
    sourceChannel: channel,
    sourceProcess: source,
    targetProcess: target,
    action,
    targetVolume,
    enabled: true,
  });
}

function connectPair(channel: SourceChannel, source: string, target: string) {
  if (source === target) {
    toast("不能把应用连到它自己");
    return;
  }
  const existing = findPair(channel, source, target);
  if (existing?.enabled) return;
  updatePairSettings(channel, source, target, existing?.action ?? "duck", existing?.target_volume ?? 0.2);
}

function togglePair(channel: SourceChannel, source: string, target: string) {
  const existing = findPair(channel, source, target);
  if (existing?.enabled) engine("remove_pair", { id: existing.id });
  else connectPair(channel, source, target);
}

patchbay.addEventListener("click", (e) => {
  const el = e.target as Element;
  if (el.closest(".col-add")) return;

  const card = el.closest<HTMLElement>(".source-card");
  const proc = card?.dataset.proc;
  if (card && proc) {
    const ch = (card.dataset.channel as SourceChannel) || "mic";
    clearHoverTimers();
    hoverPinnedByClick = true;
    openTargets(proc, ch);
    return;
  }
  if (drawerKind) {
    clearHoverTimers();
    hoverPinnedByClick = false;
    setDrawer(null);
  }
});

patchbay.addEventListener("keydown", (e) => {
  const el = e.target as HTMLElement;
  if ((e.key === "Enter" || e.key === " ") && el.classList.contains("node-card")) {
    e.preventDefault();
    el.click();
  }
});

// ---------------------------------------------------------------------------
// Node cards
// ---------------------------------------------------------------------------

interface CardView {
  proc: string;
  channel: SourceChannel;
  cls: string;
  html: string;
}

/** Keyed update: cards keep their identity so transitions and hover run uninterrupted. */
function reconcile(list: HTMLElement, views: CardView[]) {
  const wanted = new Set(views.map((v) => v.proc));
  const existing = new Map<string, HTMLElement>();
  for (const el of [...list.children] as HTMLElement[]) {
    if (wanted.has(el.dataset.proc!)) existing.set(el.dataset.proc!, el);
    else el.remove();
  }
  let cursor = list.firstElementChild;
  for (const v of views) {
    let el = existing.get(v.proc);
    if (!el) {
      el = document.createElement("div");
      el.dataset.proc = v.proc;
      el.dataset.channel = v.channel;
      el.tabIndex = 0;
      el.setAttribute("role", "button");
    }
    if (el.className !== v.cls) el.className = v.cls;
    setHtml(el, v.html);
    if (el === cursor) cursor = cursor.nextElementSibling;
    else list.insertBefore(el, cursor);
  }
}

function uniqueOrder(names: string[]): string[] {
  return [...new Set(names.map((n) => n.toLowerCase()).filter(Boolean))];
}

function cx(...parts: (string | false | undefined)[]): string {
  return parts.filter(Boolean).join(" ");
}

function renderNodes() {
  if (!snap) return;
  const s = snap;
  const pairs = s.config.pairs;
  const callApps = new Set(s.active_call_apps.map((a) => a.process_name.toLowerCase()));
  const speakerLive = new Set(s.active_speaker_apps.map((p) => p.toLowerCase()));
  const anySpeakerLive =
    speakerLive.size > 0 &&
    [...speakerLive].some(
      (p) =>
        COMMON_SOURCES.includes(p) ||
        s.config.pinned_speaker_sources.some((sp) => sp !== "*" && sp.toLowerCase() === p)
    );

  const buildCards = (channel: SourceChannel, procs: string[]): CardView[] =>
    procs.map((proc) => {
      const isAny = proc === "*";
      const isLive =
        channel === "mic" ? (isAny ? s.in_call : callApps.has(proc)) : isAny ? anySpeakerLive : speakerLive.has(proc);
      const linked = pairs.filter(
        (p) => p.source_channel === channel && p.source_process.toLowerCase() === proc && p.enabled
      );
      const summary =
        linked.length > 0
          ? linked
              .map((p) => `${labelOf(p.target_process)} ${p.action === "mute" ? "静音" : `${Math.round(p.target_volume * 100)}%`}`)
              .join(" · ")
          : "移入选择压低对象";
      const displayName =
        isAny ? (channel === "mic" ? "任意麦克风通话" : "任意语音出声") : labelOf(proc);
      const cardIcon = isAny ? icon("any") : channel === "mic" ? icon("mic") : icon("headphones");
      const liveTag =
        channel === "mic"
          ? `<span class="tag call">${isAny ? "已触发" : "占麦中"}</span>`
          : `<span class="tag speak">${isAny ? "已触发" : "出声中"}</span>`;
      const isSelected = selectedSource === proc && selectedChannel === channel && drawerKind === "target";

      return {
        proc,
        channel,
        cls: cx(
          "node-card glass source-card",
          isLive && (channel === "mic" ? "live-call" : "live-speak"),
          isSelected && "selected"
        ),
        html: `
          <div class="node-icon">${cardIcon}</div>
          <div class="node-body" title="${isAny ? displayName : escapeHtml(proc)}">
            <div class="node-name">${escapeHtml(displayName)}</div>
            <div class="node-sub">${escapeHtml(summary)}</div>
          </div>
          ${isLive ? liveTag : linked.length > 0 ? `<span class="tag">${linked.length}</span>` : ""}
          <svg class="ico chev"><use href="#i-chev" /></svg>`,
      };
    });

  const micPairs = pairs.filter((p) => p.source_channel === "mic");
  const speakerPairs = pairs.filter((p) => p.source_channel === "speaker");

  const micSources = uniqueOrder([
    ...micPairs.map((p) => p.source_process),
    ...callApps,
    selectedChannel === "mic" ? selectedSource ?? "" : "",
  ]);
  const speakerSources = uniqueOrder([
    ...speakerPairs.map((p) => p.source_process),
    ...(s.config.pinned_speaker_sources.length > 0 ? s.config.pinned_speaker_sources : ["oopz.exe"]),
    selectedChannel === "speaker" ? selectedSource ?? "" : "",
  ]);

  reconcile(micSourceList, buildCards("mic", micSources));
  reconcile(speakerSourceList, buildCards("speaker", speakerSources));
}

// ---------------------------------------------------------------------------
// Engine snapshot -> UI
// ---------------------------------------------------------------------------

function describeStatus(s: EngineSnapshot): [cls: string, text: string] {
  if (!s.config.enabled && !s.manual_test_duck) return ["paused", "已暂停"];
  if (s.in_call) {
    const who = s.active_call_apps.map((a) => a.display_name).join(" / ") || "通话中";
    return ["call", s.ducked_apps.length > 0 ? `${who} · 压音 ${s.ducked_apps.length}` : `${who} 占麦中`];
  }
  if (s.manual_test_duck) return ["test", `测试中 · 压音 ${s.ducked_apps.length}`];
  if (s.is_ducking && s.ducked_apps.length > 0) return ["call", `耳机触发 · 压音 ${s.ducked_apps.length}`];
  if (s.pending_restore_ms !== null) return ["test", `${fmtDelay(s.pending_restore_ms)} 后恢复`];
  return ["idle", "待机监听"];
}

function applySnapshot(next: EngineSnapshot) {
  snap = next;
  const cfg = next.config;

  syncTheme(next.theme);
  document.body.classList.toggle("glass-clear", cfg.clear_glass);
  document.body.classList.toggle("glass-frosted", !cfg.clear_glass);

  const [cls, text] = describeStatus(next);
  $("liveChip").className = cx("live-chip", cls);
  $("liveChip").title = text;
  $("liveChipText").textContent = text;

  const btnTest = $("btnTest");
  btnTest.classList.toggle("testing", next.manual_test_duck);
  btnTest.title = next.manual_test_duck ? "停止测试" : "模拟通话，测试压音";
  btnTest.setAttribute("aria-label", btnTest.title);

  $("btnMaster").setAttribute("aria-checked", String(cfg.enabled));
  $("btnMaster").title = cfg.enabled ? "自动压音已开启" : "自动压音已暂停";
  const btnCollapse = $("btnCollapse");
  btnCollapse.title = cfg.show_pill ? "收起为悬浮球" : "收起到托盘";
  btnCollapse.setAttribute("aria-label", btnCollapse.title);

  chkGlass.checked = cfg.clear_glass;
  chkPill.checked = cfg.show_pill;
  chkAutoDock.checked = cfg.pill_auto_dock;
  chkAutoDock.disabled = !cfg.show_pill;
  if (!isSliderBusy) {
    setRange(rangeFade, cfg.fade_duration_ms);
    valFade.textContent = fmtFade(cfg.fade_duration_ms);
    setRange(rangeDelay, cfg.restore_delay_ms);
    valDelay.textContent = fmtDelay(cfg.restore_delay_ms);
  }

  renderNodes();
  renderIgnoreList(next);
  if (!isSliderBusy && (drawerKind === "target" || drawerKind === "source-mic" || drawerKind === "source-speaker")) {
    renderPicker();
  }
}

// ---------------------------------------------------------------------------
// Soundboard tab
// ---------------------------------------------------------------------------

const chkSbMonitor = $<HTMLInputElement>("chkSbMonitor");
const chkMicMix = $<HTMLInputElement>("chkMicMix");
const rangeMicGain = $<HTMLInputElement>("rangeMicGain");
const valMicGain = $("valMicGain");
const rangeSbVolume = $<HTMLInputElement>("rangeSbVolume");
const valSbVolume = $("valSbVolume");
const sbMainList = $("sbMainList");

let sbState: SoundboardStatePayload | null = null;

function patchSoundboardConfig(patch: Partial<SoundboardConfig>) {
  if (!sbState) return;
  const sbConfig: SoundboardConfig = { ...sbState.config, ...patch };
  soundboard("update_soundboard_config", { sbConfig });
}

$("btnOpenSbOverlay").addEventListener("click", () => invoke("open_soundboard_overlay"));
$("btnPickOutput").addEventListener("click", () => setDrawer("output"));
$("btnPickMonitor").addEventListener("click", () => setDrawer("monitor"));
$("btnPickMicMix").addEventListener("click", () => setDrawer("mic-mix"));
chkSbMonitor.addEventListener("change", () => patchSoundboardConfig({ monitor_enabled: chkSbMonitor.checked }));
chkMicMix.addEventListener("change", () => {
  if (!sbState) return;
  patchSoundboardConfig({
    mic_mixer: { ...sbState.config.mic_mixer, enabled: chkMicMix.checked },
  });
});
rangeMicGain.addEventListener("input", () => (valMicGain.textContent = `${rangeMicGain.value}%`));
rangeMicGain.addEventListener("change", () => {
  if (!sbState) return;
  patchSoundboardConfig({
    mic_mixer: { ...sbState.config.mic_mixer, gain: Number(rangeMicGain.value) / 100 },
  });
});
$("btnQuickMicSong").addEventListener("click", () => {
  if (!sbState) return;
  const virtualOut =
    sbState.devices.find((d) => d.name.toLowerCase().includes("cable input") && !d.name.toLowerCase().includes("16ch")) ??
    sbState.devices.find((d) => d.is_virtual && !d.name.toLowerCase().includes("16ch")) ??
    sbState.devices.find((d) => d.is_virtual);
  if (!virtualOut) {
    toast("未检测到虚拟声卡，请先安装 VB-Audio Virtual Cable");
    return;
  }
  const realMic =
    sbState.input_devices.find((d) => d.is_default && !d.is_virtual) ??
    sbState.input_devices.find((d) => !d.is_virtual);
  const realSpeaker =
    sbState.devices.find((d) => d.is_default && !d.is_virtual) ??
    sbState.devices.find((d) => !d.is_virtual);
  patchSoundboardConfig({
    output_device: virtualOut.name,
    monitor_enabled: Boolean(realSpeaker),
    monitor_device: realSpeaker?.name ?? sbState.config.monitor_device,
    mic_mixer: {
      enabled: true,
      input_device: realMic?.name ?? sbState.config.mic_mixer.input_device,
      gain: sbState.config.mic_mixer.gain || 1.0,
    },
  });
  toast("已开启麦内放歌！在 Oopz 麦克风选择 CABLE Output 即可");
});
rangeSbVolume.addEventListener("input", () => (valSbVolume.textContent = `${rangeSbVolume.value}%`));
rangeSbVolume.addEventListener("change", () => patchSoundboardConfig({ volume: Number(rangeSbVolume.value) / 100 }));

$("formAddSound").addEventListener("submit", async (e) => {
  e.preventDefault();
  const input = $<HTMLInputElement>("inputAddSound");
  const rawPath = input.value.trim();
  if (rawPath && (await soundboard("add_sound_path", { rawPath }))) input.value = "";
});

$("sbDirChips").addEventListener("click", (e) => {
  const btn = (e.target as Element).closest<HTMLButtonElement>("button[data-path]");
  if (btn) soundboard("remove_sound_path", { rawPath: btn.dataset.path! });
});

$("btnSbStop").addEventListener("click", () => soundboard("stop_sound_playback"));
$("btnSbRescan").addEventListener("click", () => soundboard("rescan_soundboard"));

sbMainList.addEventListener("click", (e) => {
  const btn = (e.target as Element).closest<HTMLButtonElement>("button[data-act]");
  if (!btn) return;
  if (btn.dataset.act === "stop") {
    soundboard("stop_sound_playback");
  } else {
    const path = btn.closest<HTMLElement>(".clip")!.dataset.path!;
    soundboard("play_sound_file", { path, closeAfter: false });
  }
});

// --- Hotkey: press-to-record pill + on/off switch ---

const btnHotkey = $<HTMLButtonElement>("btnHotkey");
const chkHotkey = $<HTMLInputElement>("chkHotkey");
let recording = false;
let heldMods = "";

function setRecording(on: boolean) {
  recording = on;
  heldMods = "";
  invoke("set_hotkey_paused", { paused: on }).catch(() => {});
  syncMainBusy();
  renderHotkey();
}

function renderHotkey() {
  if (!sbState) return;
  const { hotkey_enabled: on, hotkey } = sbState.config;
  const failed = on && !recording && !sbState.hotkey_ok;
  chkHotkey.checked = on;
  btnHotkey.disabled = !on;
  btnHotkey.className = cx("hotkey-pill glass", recording && "recording", failed && "err");
  btnHotkey.textContent = recording ? heldMods || "按下按键…" : on ? hotkey : "已关闭";
  btnHotkey.title = recording ? "Esc 取消" : failed ? "快捷键未生效，可能被其他软件占用" : on ? "点击修改快捷键" : "";
}

/** Main key in the spelling parse_hotkey() accepts, or null for modifiers and unsupported keys. */
function hotkeyKey(e: KeyboardEvent): string | null {
  if (/^F([1-9]|1\d|2[0-4])$/.test(e.code)) return e.code;
  if (e.code === "Space" || e.code === "Tab") return e.code;
  if (e.code === "Backquote") return "`";
  if (e.code.startsWith("Numpad")) return null; // different virtual keys from the digit row
  if (/^[a-z0-9]$/i.test(e.key)) return e.key.toUpperCase();
  // Shifted digits and an active IME hide the character, so fall back to the physical key
  return /^(?:Key|Digit)([A-Z0-9])$/.exec(e.code)?.[1] ?? null;
}

function modifiersOf(e: KeyboardEvent): string[] {
  return [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift"].filter((m) => m !== false);
}

window.addEventListener(
  "keydown",
  (e) => {
    if (!recording) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.key === "Escape") {
      setRecording(false);
      return;
    }
    const key = hotkeyKey(e);
    const mods = modifiersOf(e);
    if (!key) {
      heldMods = mods.length > 0 ? `${mods.join("+")}+…` : "";
      renderHotkey();
      return;
    }
    // Allow standalone Tab / F1–F24 / `, or require Ctrl/Alt for regular letters & digits
    const isStandaloneAllowed = /^F\d/.test(key) || key === "Tab" || key === "`";
    if (e.metaKey || (!isStandaloneAllowed && !e.ctrlKey && !e.altKey)) {
      toast("可使用 Tab / F1–F24 / `，或搭配 Ctrl / Alt");
      return;
    }
    const hotkey = [...mods, key].join("+");
    setRecording(false);
    if (hotkey !== sbState?.config.hotkey) patchSoundboardConfig({ hotkey });
  },
  true
);
window.addEventListener(
  "keyup",
  (e) => {
    if (!recording) return;
    e.preventDefault();
    e.stopPropagation();
    const mods = modifiersOf(e);
    heldMods = mods.length > 0 ? `${mods.join("+")}+…` : "";
    renderHotkey();
  },
  true
);
window.addEventListener("blur", () => recording && setRecording(false));
document.addEventListener(
  "pointerdown",
  (e) => {
    if (recording && !btnHotkey.contains(e.target as Node)) setRecording(false);
  },
  true
);
btnHotkey.addEventListener("click", () => setRecording(!recording));
chkHotkey.addEventListener("change", () => patchSoundboardConfig({ hotkey_enabled: chkHotkey.checked }));

// --- Rendering ---

function renderDeviceCard(cardId: string, name: string, tip: string) {
  const device = sbState!.devices.find((d) => (name ? d.name === name : d.is_default));
  const card = $(cardId);
  card.title = [name ? "" : "跟随系统默认", device?.name ?? name, tip].filter(Boolean).join("\n");
  card.querySelector(".node-name")!.textContent = name || device?.name || "系统默认设备";
  setHtml(card.querySelector(".badges")!, deviceBadges(device));
}

function renderSoundboard(s: SoundboardStatePayload) {
  sbState = s;
  const cfg = s.config;

  renderHotkey();
  $("sbError").textContent = s.last_error ?? "";
  $("sbError").classList.toggle("hidden", !s.last_error);

  const isVirtual = s.devices.some((d) => d.name === cfg.output_device && d.is_virtual);
  renderDeviceCard(
    "cardOutput",
    cfg.output_device,
    isVirtual ? "在通话软件里把麦克风设为对应的虚拟设备，对方就能听到" : "不是虚拟声卡，声音只在本机播放"
  );
  const systemDefault = s.devices.find((d) => d.is_default)?.name ?? "";
  const sameDevice = (cfg.monitor_device || systemDefault) === (cfg.output_device || systemDefault);
  renderDeviceCard("cardMonitor", cfg.monitor_device, sameDevice ? "与主输出是同一设备，无需监听" : "");
  $("cardMonitor").classList.toggle("off", !cfg.monitor_enabled);
  chkSbMonitor.checked = cfg.monitor_enabled;

  // Real-time mic-to-virtual-cable passthrough card
  const mm = cfg.mic_mixer;
  const micCard = $("cardMicMix");
  const inDev = s.input_devices.find((d) => (mm.input_device ? d.name === mm.input_device : d.is_default));
  micCard.title =
    "开启后将真实麦克风与快捷播放音频实时混入「主输出」虚拟声卡，在 Oopz/Discord 里选对应虚拟麦即可不断麦播音频";
  micCard.querySelector(".node-name")!.textContent = mm.input_device || inDev?.name || "系统默认麦克风";
  setHtml(
    micCard.querySelector(".badges")!,
    s.mixer_status.running
      ? `<span class="tag speak">混音中</span>`
      : mm.enabled
        ? `<span class="tag warn">未启动</span>`
        : ""
  );
  micCard.classList.toggle("off", !mm.enabled);
  chkMicMix.checked = mm.enabled;
  if (!rangeMicGain.matches(":active")) {
    const gPct = Math.round((mm.gain || 1.0) * 100);
    setRange(rangeMicGain, gPct);
    valMicGain.textContent = `${gPct}%`;
  }
  const mixErr = $("micMixError");
  mixErr.textContent = s.mixer_status.last_error ?? "";
  mixErr.classList.toggle("hidden", !s.mixer_status.last_error);

  if (!rangeSbVolume.matches(":active")) {
    const pct = Math.round(cfg.volume * 100);
    setRange(rangeSbVolume, pct);
    valSbVolume.textContent = `${pct}%`;
  }

  const chip = (path: string, kind: string) => `
    <span class="chip" title="${escapeHtml(path)}">
      ${icon(kind)}<span>${escapeHtml(path.split(/[\\/]/).filter(Boolean).pop() || path)}</span>
      <button class="ghost-x" data-path="${escapeHtml(path)}" title="移除" aria-label="移除">${icon("close")}</button>
    </span>`;
  setHtml(
    $("sbDirChips"),
    cfg.scan_dirs.map((p) => chip(p, "folder")).join("") + cfg.extra_files.map((p) => chip(p, "music")).join("")
  );

  $("sbClipCount").textContent = String(s.items.length);
  $<HTMLButtonElement>("btnSbStop").disabled = s.playing_path === null;

  setHtml(
    sbMainList,
    s.items.length === 0
      ? `<div class="empty">还没有音频</div>`
      : s.items
          .map(
            (item) => `
        <div class="clip" data-path="${escapeHtml(item.path)}">
          <button class="clip-play glass" data-act="play"></button>
          <div class="node-body" title="${escapeHtml(item.path)}">
            <div class="node-name">${escapeHtml(item.name)}</div>
          </div>
          <span class="eq"><i></i><i></i><i></i></span>
          <span class="tag">${escapeHtml(item.ext)}</span>
          <button class="btn danger glass" data-act="stop">${icon("stop")}停止</button>
        </div>`
          )
          .join("")
  );
  sbMainList.querySelectorAll<HTMLElement>(".clip").forEach((clip) => {
    const playing = clip.dataset.path === s.playing_path;
    clip.classList.toggle("playing", playing);
    const btn = clip.querySelector<HTMLButtonElement>(".clip-play")!;
    setHtml(btn, icon(playing ? "replay" : "play"));
    btn.title = playing ? "重播" : "播放";
    btn.setAttribute("aria-label", btn.title);
  });

  if (drawerKind === "output" || drawerKind === "monitor" || drawerKind === "mic-mix") renderPicker();
}

// ---------------------------------------------------------------------------

async function init() {
  const [initial, initialSb] = await Promise.all([
    invoke<EngineSnapshot>("get_state"),
    invoke<SoundboardStatePayload>("get_soundboard_state"),
  ]);
  applySnapshot(initial);
  renderSoundboard(initialSb);

  await listen<EngineSnapshot>("voxduck://state", (ev) => applySnapshot(ev.payload));
  await listen<SoundboardStatePayload>("voxduck://soundboard", (ev) => renderSoundboard(ev.payload));
  await listen<{ origin_x: string; origin_y: string; side?: string; tab?: string | null }>("voxduck://morph-open", (ev) => {
    cancelBlankCollapse();
    windowFrame.classList.toggle("from-left", ev.payload.side === "left");
    windowFrame.style.transformOrigin = `${ev.payload.origin_x} ${ev.payload.origin_y}`;
    if (ev.payload.tab === "soundboard") {
      viewSwitch.dataset.active = "soundboard";
      viewSwitch.querySelectorAll("button").forEach((b) => b.classList.toggle("active", b.dataset.view === "soundboard"));
      setDrawer(null);
      patchbay.classList.add("hidden");
      soundboardView.classList.remove("hidden");
    } else if (ev.payload.tab === "settings") {
      setDrawer("settings");
    }
    windowFrame.classList.remove("morph-leaving");
    windowFrame.classList.add("morph-entering");
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        windowFrame.classList.remove("morph-entering");
      })
    );
  });
  await listen("voxduck://auto-collapse", () => {
    if (!isMainBusy()) collapseBackToOrb();
  });
}

init();
