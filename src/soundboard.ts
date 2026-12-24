import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { escapeHtml, syncTheme } from "./shared";
import type { EngineSnapshot, SoundboardStatePayload } from "./types";

const sbHotkey = document.getElementById("sbHotkey")!;
const sbHotkeyHint = document.getElementById("sbHotkeyHint")!;
const sbPlayHint = document.getElementById("sbPlayHint")!;
const sbClickHint = document.getElementById("sbClickHint")!;
const sbDevice = document.getElementById("sbDevice")!;
const sbVirtual = document.getElementById("sbVirtual")!;
const sbList = document.getElementById("sbList")!;
const sbStopBtn = document.getElementById("sbStopBtn") as HTMLButtonElement;

const lens = document.createElement("div");
lens.className = "sb-lens glass";

let state: SoundboardStatePayload | null = null;
let rows: HTMLElement[] = [];
let itemsKey: string | null = null;
let shownIndex = -1;

// Index last chosen by the pointer: that row is already under the cursor, so it must not be scrolled
let hoverIndex = -1;
let lastPointer: { x: number; y: number } | null = null;

function buildRows(s: SoundboardStatePayload) {
  if (s.items.length === 0) {
    rows = [];
    sbList.innerHTML = `<div class="sb-empty">还没有音频<br />在主面板「播放」中添加</div>`;
    return;
  }
  sbList.innerHTML = s.items
    .map(
      (item, idx) => `
        <div class="sb-item" data-idx="${idx}">
          <span class="sb-play-btn" aria-hidden="true">
            <svg viewBox="0 0 24 24"><path d="M8 5.6v12.8a.8.8 0 0 0 1.2.7l10-6.4a.8.8 0 0 0 0-1.4l-10-6.4a.8.8 0 0 0-1.2.7z" /></svg>
          </span>
          <span class="sb-name">${escapeHtml(item.name)}</span>
          <span class="sb-eq"><i></i><i></i><i></i></span>
          <span class="sb-ext">${escapeHtml(item.ext)}</span>
        </div>`
    )
    .join("");
  rows = [...sbList.querySelectorAll<HTMLElement>(".sb-item")];
  sbList.prepend(lens);
}

function moveSpotlight(index: number, instant: boolean) {
  const row = rows[index];
  if (!row) return;
  lens.classList.toggle("jump", instant);
  lens.style.transform = `translateY(${row.offsetTop}px)`;
  if (index !== hoverIndex) {
    sbList.scrollTo({
      top: row.offsetTop - (sbList.clientHeight - row.offsetHeight) / 2,
      behavior: instant ? "instant" : "smooth",
    });
  }
}

function render(s: SoundboardStatePayload) {
  const justOpened = s.open && !state?.open;
  state = s;

  const hotkey = s.config.hotkey || "Tab";
  const hotkeyOn = s.config.hotkey_enabled;
  sbHotkey.textContent = hotkeyOn ? hotkey : "已关闭";
  sbHotkey.classList.toggle("off", !hotkeyOn);
  sbPlayHint.classList.toggle("hidden", !hotkeyOn);
  sbClickHint.classList.toggle("hidden", hotkeyOn);
  sbHotkeyHint.textContent = hotkey;

  const output = s.config.output_device;
  sbDevice.textContent = `${output || "系统默认输出"}${s.config.monitor_enabled ? " + 本地监听" : ""}`;
  sbDevice.title = sbDevice.textContent;
  sbVirtual.classList.toggle("hidden", !s.devices.some((d) => d.name === output && d.is_virtual));
  sbStopBtn.disabled = s.playing_path === null;

  const key = JSON.stringify(s.items.map((i) => [i.path, i.ext]));
  const rebuilt = key !== itemsKey;
  if (rebuilt) {
    itemsKey = key;
    buildRows(s);
  }

  rows.forEach((row, idx) => {
    row.classList.toggle("selected", idx === s.selected_index);
    row.classList.toggle("playing", s.items[idx].path === s.playing_path);
    row.style.setProperty("--d", String(Math.min(4, Math.abs(idx - s.selected_index))));
  });

  if (justOpened) {
    // Forget the previous session's pointer; the window opens underneath the cursor
    hoverIndex = -1;
    lastPointer = null;
    lens.classList.remove("bloom");
    void lens.offsetWidth;
    lens.classList.add("bloom");
  }
  if (rebuilt || justOpened || s.selected_index !== shownIndex) {
    const farJump = Math.abs(s.selected_index - shownIndex) > 4; // e.g. wrapping last -> first
    moveSpotlight(s.selected_index, rebuilt || justOpened || farJump);
    shownIndex = s.selected_index;
    if (hoverIndex !== shownIndex) hoverIndex = -1;
  }
}

function select(index: number) {
  invoke("select_sound_index", { index });
}

function play(index: number) {
  const item = state?.items[index];
  if (item) invoke("play_sound_file", { path: item.path, closeAfter: true });
}

// Wheel scrolling slides rows under a resting cursor, which also fires mouse events.
// Only a pointer that really moved may take over the selection.
sbList.addEventListener("mousemove", (e) => {
  const moved = lastPointer !== null && (lastPointer.x !== e.screenX || lastPointer.y !== e.screenY);
  lastPointer = { x: e.screenX, y: e.screenY };
  if (!moved || !state) return;
  const row = (e.target as Element).closest<HTMLElement>(".sb-item");
  const idx = row ? Number(row.dataset.idx) : -1;
  if (idx < 0 || idx === hoverIndex) return;
  hoverIndex = idx;
  if (idx !== state.selected_index) select(idx);
});

sbList.addEventListener("click", (e) => {
  const row = (e.target as Element).closest<HTMLElement>(".sb-item");
  if (row) play(Number(row.dataset.idx));
});

sbStopBtn.addEventListener("click", () => invoke("stop_sound_playback"));

// Keyboard support when overlay has focus
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    invoke("close_soundboard_overlay");
    return;
  }
  const count = state?.items.length ?? 0;
  if (!state || count === 0) return;
  if (e.key === "ArrowDown") {
    e.preventDefault();
    select((state.selected_index + 1) % count);
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    select((state.selected_index - 1 + count) % count);
  } else if (e.key === "Enter") {
    e.preventDefault();
    play(state.selected_index);
  }
});

// Right-click inside window cancels
window.addEventListener("contextmenu", (e) => {
  e.preventDefault();
  invoke("close_soundboard_overlay");
});

async function init() {
  const [eng, sb] = await Promise.all([
    invoke<EngineSnapshot>("get_state"),
    invoke<SoundboardStatePayload>("get_soundboard_state"),
  ]);
  syncTheme(eng.theme);
  render(sb);
  await listen<EngineSnapshot>("voxduck://state", (ev) => syncTheme(ev.payload.theme));
  await listen<SoundboardStatePayload>("voxduck://soundboard", (ev) => render(ev.payload));
}

init();
