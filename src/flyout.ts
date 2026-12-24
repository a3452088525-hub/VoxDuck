import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { escapeHtml, syncTheme } from "./shared";
import type { DuckAction, DuckPair, EngineSnapshot, SourceChannel } from "./types";

const stage = document.getElementById("flyoutStage")!;
const audioCol = document.getElementById("audioCol")!;
const audioRoller = document.getElementById("audioRoller")!;
const audioPos = document.getElementById("audioPos")!;
const mediaCol = document.getElementById("mediaCol")!;
const mediaTitle = document.getElementById("mediaTitle")!;
const mediaPos = document.getElementById("mediaPos")!;
const mediaSearch = document.getElementById("mediaSearch") as HTMLInputElement;
const mediaRoller = document.getElementById("mediaRoller")!;
const btnDockPlay = document.getElementById("btnDockPlay")!;
const btnDockPower = document.getElementById("btnDockPower")!;
const btnDockSettings = document.getElementById("btnDockSettings")!;

const icon = (name: string) => `<svg class="ico"><use href="#i-${name}" /></svg>`;

const FRIENDLY_MAP: Record<string, string> = {
  "*": "任意语音",
  "oopz.exe": "Oopz",
  "kook.exe": "KOOK",
  "discord.exe": "Discord",
  "wechat.exe": "微信",
  "weixin.exe": "微信",
  "qq.exe": "QQ",
  "wemeetapp.exe": "腾讯会议",
  "teams.exe": "Teams",
  "ms-teams.exe": "Teams",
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
};

const COMMON_TARGETS = [
  "cloudmusic.exe",
  "qqmusic.exe",
  "spotify.exe",
  "msedge.exe",
  "chrome.exe",
  "bilibili.exe",
  "potplayermini64.exe",
  "firefox.exe",
  "vlc.exe",
];

function labelOf(proc: string): string {
  return FRIENDLY_MAP[proc.toLowerCase()] ?? proc.replace(/\.exe$/i, "");
}

function mediaIconOf(proc: string): string {
  if (/music|spotify|foobar|aimp/.test(proc)) return icon("music");
  if (/^(msedge|chrome|firefox|brave|opera)\.exe$/.test(proc)) return icon("globe");
  if (/potplayer|vlc|mpv|bilibili|video|player/.test(proc)) return icon("film");
  return icon("app");
}

function uniqueOrder(names: string[]): string[] {
  return [...new Set(names.map((n) => n.toLowerCase()).filter(Boolean))];
}

interface SourceCardItem {
  key: string;
  channel: SourceChannel;
  proc: string;
}

let snap: EngineSnapshot | null = null;
let sourceItems: SourceCardItem[] = [];
let audioIdx = 0;
let level2Open = false;
let mediaProcs: string[] = [];
let mediaIdx = 0;
let closing = false;
let isSliderBusy = false;
let blankTimer: number | null = null;

function isBusy(): boolean {
  return isSliderBusy || document.activeElement === mediaSearch || mediaSearch.value.trim().length > 0;
}

function syncBusy() {
  invoke("set_flyout_busy", { busy: isBusy() }).catch(() => {});
}

function cancelBlankTimer() {
  if (blankTimer !== null) {
    window.clearTimeout(blankTimer);
    blankTimer = null;
  }
}

function scheduleBlankClose() {
  if (blankTimer !== null || closing || isBusy()) return;
  blankTimer = window.setTimeout(() => {
    blankTimer = null;
    if (!closing && !isBusy()) doClose();
  }, 3000);
}

async function doClose() {
  if (closing) return;
  cancelBlankTimer();
  closing = true;
  stage.classList.add("closing");
  stage.classList.remove("open");
  mediaCol.classList.remove("open");
  await new Promise((r) => setTimeout(r, 150));
  try {
    await invoke("close_flyout");
  } finally {
    stage.classList.remove("closing");
    level2Open = false;
    mediaSearch.value = "";
    closing = false;
    syncBusy();
  }
}

async function engine(cmd: string, args?: Record<string, unknown>) {
  try {
    applySnapshot(await invoke<EngineSnapshot>(cmd, args));
  } catch (err) {
    console.error(err);
  }
}

function findPair(channel: SourceChannel, source: string, target: string): DuckPair | undefined {
  return snap?.config.pairs.find(
    (p) =>
      p.source_channel === channel &&
      p.source_process.toLowerCase() === source &&
      p.target_process.toLowerCase() === target
  );
}

/** Map every item to a circular signed slot (-2, -1, 0, +1, +2) around `center`. */
function circularSlot(idx: number, center: number, total: number): number {
  if (total <= 1) return 0;
  if (total === 2) return idx === center ? 0 : 1;
  let diff = idx - center;
  const half = total / 2;
  if (diff > half) diff -= total;
  if (diff < -half) diff += total;
  if (diff < -2) return -2;
  if (diff > 2) return 2;
  return diff;
}

const htmlCache = new WeakMap<Element, string>();
function setHtmlIfChanged(el: Element, html: string) {
  if (htmlCache.get(el) === html) return;
  htmlCache.set(el, html);
  el.innerHTML = html;
}

/** Persistent keyed reconciliation so DOM nodes survive wheel ticks and CSS 3D transitions actually play! */
function reconcileRoller(
  container: HTMLElement,
  entries: { key: string; slot: number; idx: number; html: string }[]
) {
  const wanted = new Set(entries.map((e) => e.key));
  const existing = new Map<string, HTMLElement>();
  for (const child of [...container.children] as HTMLElement[]) {
    const k = child.dataset.key;
    if (k && wanted.has(k)) existing.set(k, child);
    else child.remove();
  }
  for (const e of entries) {
    let el = existing.get(e.key);
    if (!el) {
      el = document.createElement("div");
      el.className = "roller-slot";
      el.dataset.key = e.key;
      // Start off-axis slightly so freshly entering cards glide smoothly into place
      el.dataset.slot = String(e.slot > 0 ? 2 : e.slot < 0 ? -2 : 0);
      setHtmlIfChanged(el, e.html);
      container.append(el);
      void el.offsetWidth; // trigger initial layout so transition glides to target slot
    } else {
      setHtmlIfChanged(el, e.html);
    }
    el.dataset.idx = String(e.idx);
    el.dataset.slot = String(e.slot);
  }
}

function renderAudioRoller() {
  if (!snap) return;
  const s = snap;
  const pairs = s.config.pairs;
  const callApps = new Set(s.active_call_apps.map((a) => a.process_name.toLowerCase()));
  const spkLive = new Set(s.active_speaker_apps.map((p) => p.toLowerCase()));

  const micProcs = uniqueOrder([
    ...pairs.filter((p) => p.source_channel === "mic").map((p) => p.source_process),
    ...callApps,
    "oopz.exe",
    "*",
  ]);
  const spkProcs = uniqueOrder([
    ...pairs.filter((p) => p.source_channel === "speaker").map((p) => p.source_process),
    ...(s.config.pinned_speaker_sources.length > 0 ? s.config.pinned_speaker_sources : ["oopz.exe"]),
  ]);

  const prevKey = sourceItems[audioIdx]?.key ?? null;
  sourceItems = [
    ...micProcs.map((proc) => ({ key: `mic:${proc}`, channel: "mic" as const, proc })),
    ...spkProcs.map((proc) => ({ key: `speaker:${proc}`, channel: "speaker" as const, proc })),
  ];
  if (prevKey) {
    const found = sourceItems.findIndex((x) => x.key === prevKey);
    if (found >= 0) audioIdx = found;
  }
  if (audioIdx >= sourceItems.length) audioIdx = 0;

  audioPos.textContent = sourceItems.length > 0 ? `${audioIdx + 1} / ${sourceItems.length}` : "0 / 0";

  const entries = sourceItems.map((item, idx) => {
    const slot = circularSlot(idx, audioIdx, sourceItems.length);
    const isAny = item.proc === "*";
    const isLive =
      item.channel === "mic" ? (isAny ? s.in_call : callApps.has(item.proc)) : spkLive.has(item.proc);
    const linked = pairs.filter(
      (p) => p.source_channel === item.channel && p.source_process.toLowerCase() === item.proc && p.enabled
    );
    const name = isAny ? (item.channel === "mic" ? "任意麦" : "任意语音") : labelOf(item.proc);
    const sub =
      linked.length > 0
        ? linked
            .map((p) => `${labelOf(p.target_process)} ${p.action === "mute" ? "静音" : `${Math.round(p.target_volume * 100)}%`}`)
            .join(" · ")
        : slot === 0
          ? "点击或滚轮查看流媒体"
          : "滚动切到此名片";
    const ico = isAny ? icon("any") : item.channel === "mic" ? icon("mic") : icon("headphones");
    const cls = [
      "audio-card card-glass",
      slot === 0 ? "focus" : "",
      isLive ? (item.channel === "mic" ? "live-mic" : "live-spk") : "",
    ]
      .filter(Boolean)
      .join(" ");

    return {
      key: item.key,
      slot,
      idx,
      html: `
        <button class="${cls}" data-slot="${slot}" data-idx="${idx}">
          <span class="ac-ico">${ico}</span>
          <span class="ac-body">
            <span class="ac-top">
              <span class="ac-name">${escapeHtml(name)}</span>
              <span class="ch-badge ${item.channel === "mic" ? "mic" : "spk"}">${item.channel === "mic" ? "麦" : "耳"}</span>
            </span>
            <span class="ac-sub">${escapeHtml(sub)}</span>
          </span>
          ${linked.length > 0 ? `<span class="ac-count">${linked.length}</span>` : ""}
        </button>`,
    };
  });

  reconcileRoller(audioRoller, entries);
  btnDockPower.classList.toggle("on", s.config.enabled);
  btnDockPower.classList.toggle("off", !s.config.enabled);
}

function renderMediaRoller() {
  if (!snap || !level2Open || !sourceItems[audioIdx]) {
    mediaCol.classList.remove("open");
    return;
  }
  const s = snap;
  const item = sourceItems[audioIdx];
  const isAny = item.proc === "*";
  mediaTitle.textContent =
    item.channel === "mic"
      ? isAny
        ? "任意麦 → 流媒体"
        : `${labelOf(item.proc)} 麦 → 流媒体`
      : isAny
        ? "任意语音 → 流媒体"
        : `${labelOf(item.proc)} 耳 → 流媒体`;

  const hidden = new Set(
    [...s.config.ignored_capture_apps, ...s.active_call_apps.map((a) => a.process_name)].map((p) => p.toLowerCase())
  );
  const playback = new Map(s.playback_apps.map((a) => [a.process_name.toLowerCase(), a]));
  const live = new Set([...playback].filter(([, a]) => a.active).map(([p]) => p));
  const linked = new Map(
    s.config.pairs
      .filter((p) => p.source_channel === item.channel && p.source_process.toLowerCase() === item.proc && p.enabled)
      .map((p) => [p.target_process.toLowerCase(), p])
  );

  const prevTarget = mediaProcs[mediaIdx] ?? null;
  const query = mediaSearch.value.trim().toLowerCase();
  mediaProcs = uniqueOrder([
    ...linked.keys(),
    ...[...playback.keys()].filter((p) => !hidden.has(p)),
    ...s.config.pinned_targets,
    ...COMMON_TARGETS,
  ])
    .filter((p) => p !== "*" && p !== item.proc)
    .filter((p) => !query || `${labelOf(p)} ${p} ${playback.get(p)?.display_name ?? ""}`.toLowerCase().includes(query));

  if (prevTarget) {
    const found = mediaProcs.indexOf(prevTarget);
    if (found >= 0) mediaIdx = found;
  }
  if (mediaIdx >= mediaProcs.length) mediaIdx = 0;

  mediaPos.textContent = mediaProcs.length > 0 ? `${mediaIdx + 1} / ${mediaProcs.length}` : "0 / 0";

  if (mediaProcs.length === 0) {
    mediaRoller.innerHTML = `<div class="empty card-glass">没有匹配的流媒体</div>`;
    mediaCol.classList.add("open");
    return;
  }

  const entries = mediaProcs.map((proc, idx) => {
    const slot = circularSlot(idx, mediaIdx, mediaProcs.length);
    const pair = linked.get(proc);
    const app = playback.get(proc);
    const isMute = pair?.action === "mute";
    const pct = pair ? Math.max(5, Math.min(80, Math.round((pair.target_volume || 0.2) * 100))) : 20;
    const f = ((pct - 5) / 75).toFixed(4);
    const showInline = slot === 0 && Boolean(pair);

    return {
      key: `${item.key}:${proc}`,
      slot,
      idx,
      html: `
        <div class="media-item card-glass ${slot === 0 ? "focus" : ""} ${pair ? "checked" : ""}" data-proc="${escapeHtml(proc)}">
          <button class="media-row" data-slot="${slot}" data-idx="${idx}" data-proc="${escapeHtml(proc)}">
            <span class="m-ico">${mediaIconOf(proc)}</span>
            <span class="m-body">
              <span class="m-name">${escapeHtml(labelOf(proc))}</span>
              <span class="m-sub">${escapeHtml(proc)}</span>
            </span>
            ${live.has(proc) ? `<span class="live-dot" title="发声中"></span>` : ""}
            ${app ? `<span class="m-vol">${app.muted ? "静音" : `${Math.round(app.volume * 100)}%`}</span>` : ""}
            <span class="m-check">${icon("check")}</span>
          </button>
          ${
            showInline
              ? `<div class="media-ctrl">
                  <button class="mini-chip ${!isMute ? "on" : ""}" data-act="duck" type="button">压低</button>
                  <button class="mini-chip mute ${isMute ? "on" : ""}" data-act="mute" type="button">静音</button>
                  ${
                    isMute
                      ? `<span class="mini-pct">已静音</span>`
                      : `<input class="mini-vol" type="range" min="5" max="80" step="5" value="${pct}" style="--f:${f}" /><span class="mini-pct">${pct}%</span>`
                  }
                </div>`
              : ""
          }
        </div>`,
    };
  });

  reconcileRoller(mediaRoller, entries);
  mediaCol.classList.add("open");
}

function openLevel2() {
  if (!level2Open) {
    level2Open = true;
    mediaIdx = 0;
    invoke("set_flyout_level2", { open: true }).catch(() => {});
  }
  renderMediaRoller();
}

function applySnapshot(next: EngineSnapshot) {
  snap = next;
  syncTheme(next.theme);
  renderAudioRoller();
  if (!isSliderBusy && level2Open) renderMediaRoller();
}

// Level 1: hover onto center audio card -> immediately pop out Level 2 streaming roller!
audioRoller.addEventListener("mouseover", (e) => {
  const card = (e.target as Element).closest<HTMLElement>(".audio-card");
  if (!card) return;
  if (Number(card.dataset.slot) === 0) {
    openLevel2();
  }
});

audioRoller.addEventListener("click", (e) => {
  const card = (e.target as Element).closest<HTMLElement>(".audio-card");
  if (!card) return;
  const idx = Number(card.dataset.idx);
  if (idx !== audioIdx) {
    audioIdx = idx;
    mediaIdx = 0;
    renderAudioRoller();
  }
  openLevel2();
});

// Mouse wheel over Level 1 smoothly rolls the 3 audio namecards up/down
audioCol.addEventListener(
  "wheel",
  (e) => {
    if (sourceItems.length <= 1) return;
    e.preventDefault();
    const dir = e.deltaY > 0 ? 1 : -1;
    audioIdx = (audioIdx + dir + sourceItems.length) % sourceItems.length;
    mediaIdx = 0;
    renderAudioRoller();
    openLevel2();
  },
  { passive: false }
);

// Mouse wheel over Level 2 smoothly rolls the 3 streaming/media namecards up/down
mediaCol.addEventListener(
  "wheel",
  (e) => {
    if (mediaProcs.length <= 1) return;
    e.preventDefault();
    const dir = e.deltaY > 0 ? 1 : -1;
    mediaIdx = (mediaIdx + dir + mediaProcs.length) % mediaProcs.length;
    renderMediaRoller();
  },
  { passive: false }
);

// Level 2 interactions
mediaRoller.addEventListener("pointerdown", (e) => {
  if ((e.target as Element).closest(".mini-vol")) {
    isSliderBusy = true;
    syncBusy();
  }
});
window.addEventListener("pointerup", () => {
  if (isSliderBusy) {
    isSliderBusy = false;
    syncBusy();
  }
});

mediaRoller.addEventListener("click", (e) => {
  const item = sourceItems[audioIdx];
  if (!item) return;

  const chip = (e.target as Element).closest<HTMLButtonElement>(".mini-chip");
  if (chip) {
    const target = chip.closest<HTMLElement>(".media-item")?.dataset.proc;
    if (!target) return;
    const existing = findPair(item.channel, item.proc, target);
    const action: DuckAction = chip.dataset.act === "mute" ? "mute" : "duck";
    const vol = action === "mute" ? 0 : existing?.target_volume || 0.2;
    engine("upsert_pair", {
      sourceChannel: item.channel,
      sourceProcess: item.proc,
      targetProcess: target,
      action,
      targetVolume: vol,
      enabled: true,
    });
    return;
  }

  const row = (e.target as Element).closest<HTMLElement>(".media-row");
  if (!row) return;
  const slot = Number(row.dataset.slot);
  const idx = Number(row.dataset.idx);
  // Clicking top/bottom card rolls it into center focus; clicking center card toggles pair!
  if (slot !== 0) {
    mediaIdx = idx;
    renderMediaRoller();
    return;
  }

  const target = row.dataset.proc!;
  const existing = findPair(item.channel, item.proc, target);
  if (existing?.enabled) {
    engine("remove_pair", { id: existing.id });
  } else {
    engine("upsert_pair", {
      sourceChannel: item.channel,
      sourceProcess: item.proc,
      targetProcess: target,
      action: existing?.action ?? "duck",
      targetVolume: existing?.target_volume ?? 0.2,
      enabled: true,
    });
  }
});

mediaRoller.addEventListener("input", (e) => {
  const input = (e.target as Element).closest<HTMLInputElement>(".mini-vol");
  if (!input) return;
  const min = Number(input.min);
  const max = Number(input.max);
  input.style.setProperty("--f", String((Number(input.value) - min) / (max - min)));
  const pct = input.parentElement?.querySelector(".mini-pct");
  if (pct) pct.textContent = `${input.value}%`;
});

mediaRoller.addEventListener("change", (e) => {
  const input = (e.target as Element).closest<HTMLInputElement>(".mini-vol");
  const item = sourceItems[audioIdx];
  if (!input || !item) return;
  const target = input.closest<HTMLElement>(".media-item")?.dataset.proc;
  if (!target) return;
  isSliderBusy = false;
  syncBusy();
  engine("upsert_pair", {
    sourceChannel: item.channel,
    sourceProcess: item.proc,
    targetProcess: target,
    action: "duck",
    targetVolume: Number(input.value) / 100,
    enabled: true,
  });
});

mediaSearch.addEventListener("input", () => {
  mediaIdx = 0;
  syncBusy();
  renderMediaRoller();
});
mediaSearch.addEventListener("focus", syncBusy);
mediaSearch.addEventListener("blur", () => setTimeout(syncBusy, 30));

// Mini dock buttons
btnDockPlay.addEventListener("click", () => invoke("expand_from_orb", { tab: "soundboard" }));
btnDockSettings.addEventListener("click", () => invoke("expand_from_orb", { tab: "settings" }));
btnDockPower.addEventListener("click", () => engine("toggle_enabled"));

// Blank-space 3s auto-retract & immediate blank-click dismiss
document.addEventListener("mousemove", (e) => {
  const el = e.target as Element | null;
  const overCard = Boolean(el?.closest(".audio-col, .media-col.open"));
  if (overCard || isBusy()) {
    cancelBlankTimer();
  } else {
    scheduleBlankClose();
  }
});
document.addEventListener("mouseleave", () => scheduleBlankClose());
stage.addEventListener("click", (e) => {
  if (!(e.target as Element).closest(".audio-col, .media-col.open")) {
    doClose();
  }
});
// Clicking another window / desktop immediately dismisses the floating cards
window.addEventListener("blur", () => {
  isSliderBusy = false;
  syncBusy();
  if (!closing && stage.classList.contains("open")) {
    doClose();
  }
});

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") doClose();
});

function openStage(side?: string) {
  cancelBlankTimer();
  closing = false;
  isSliderBusy = false;
  if (side) {
    document.body.classList.toggle("side-left", side === "left");
    document.body.classList.toggle("side-right", side !== "left");
  }
  mediaSearch.value = "";
  level2Open = false;
  invoke("set_flyout_level2", { open: false }).catch(() => {});
  syncBusy();
  mediaCol.classList.remove("open");
  renderAudioRoller();
  stage.classList.remove("closing");
  requestAnimationFrame(() => stage.classList.add("open"));
  // Start 3s idle timer right away in case cursor never enters the flyout
  scheduleBlankClose();
}

async function init() {
  // Attach event listeners FIRST so we never miss a fast initial flyout-open event
  await listen<EngineSnapshot>("voxduck://state", (ev) => applySnapshot(ev.payload));
  await listen<{ side: string }>("voxduck://flyout-open", (ev) => openStage(ev.payload.side));
  await listen("voxduck://flyout-close", () => {
    if (!isBusy()) doClose();
  });

  applySnapshot(await invoke<EngineSnapshot>("get_state"));
  // If window became visible before the listener attached, show cards immediately
  if (!document.hidden && !stage.classList.contains("open")) {
    openStage();
  }
}

init();
