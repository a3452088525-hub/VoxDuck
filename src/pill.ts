import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { syncTheme } from "./shared";
import type { EngineSnapshot } from "./types";

const starOrb = document.getElementById("starOrb") as HTMLButtonElement;
const appWindow = getCurrentWindow();

let pointerDown = false;
let didDrag = false;
let downX = 0;
let downY = 0;
let expanding = false;
let hoverExpandTimer: number | null = null;

function cancelHoverExpand() {
  if (hoverExpandTimer !== null) {
    window.clearTimeout(hoverExpandTimer);
    hoverExpandTimer = null;
  }
  starOrb.classList.remove("waking");
}

function triggerFlyout() {
  if (expanding) return;
  cancelHoverExpand();
  invoke("open_flyout_from_orb").catch(() => {});
}

function triggerFullPanel() {
  if (expanding) return;
  cancelHoverExpand();
  expanding = true;
  starOrb.classList.add("expanding");
  setTimeout(async () => {
    try {
      await invoke("expand_from_orb", { tab: null });
    } finally {
      starOrb.classList.remove("expanding");
      expanding = false;
    }
  }, 135);
}

// Hover on the Star Orb plays the bloom animation and instantly opens Level-1 floating audio cards
starOrb.addEventListener("mouseenter", () => {
  if (pointerDown || didDrag || expanding) return;
  cancelHoverExpand();
  starOrb.classList.add("waking");
  hoverExpandTimer = window.setTimeout(() => {
    hoverExpandTimer = null;
    if (!pointerDown && !didDrag && !expanding && starOrb.matches(":hover")) {
      triggerFlyout();
    }
  }, 40);
});

starOrb.addEventListener("mouseleave", () => {
  cancelHoverExpand();
});

// Distinguish clean click (open full settings/playback window) vs drag (reposition orb)
starOrb.addEventListener("mousedown", (e) => {
  if (e.button !== 0) return;
  cancelHoverExpand();
  pointerDown = true;
  didDrag = false;
  downX = e.screenX;
  downY = e.screenY;
});

window.addEventListener("mousemove", async (e) => {
  if (!pointerDown || didDrag) return;
  const dist = Math.hypot(e.screenX - downX, e.screenY - downY);
  if (dist >= 5) {
    didDrag = true;
    pointerDown = false;
    cancelHoverExpand();
    await invoke("set_pill_dragging", { dragging: true });
    try {
      await appWindow.startDragging();
    } finally {
      setTimeout(() => {
        invoke("set_pill_dragging", { dragging: false });
      }, 240);
    }
  }
});

window.addEventListener("mouseup", () => {
  if (!pointerDown) return;
  pointerDown = false;
  if (didDrag) return;
  triggerFullPanel();
});

function render(snap: EngineSnapshot) {
  const { enabled } = snap.config;
  const inCall = snap.in_call && enabled;
  // Audio stays lowered for a moment after hanging up; keep the ducking look until it is restored
  const isDucking = snap.is_ducking && enabled && !snap.manual_test_duck;
  const isCall = inCall || isDucking;
  const isTest = snap.manual_test_duck && !isCall;
  const isPaused = !enabled && !snap.manual_test_duck;

  syncTheme(snap.theme);
  starOrb.classList.toggle("state-call", isCall);
  starOrb.classList.toggle("state-test", isTest);
  starOrb.classList.toggle("state-paused", isPaused);

  const count = snap.ducked_apps.length;
  let title: string;
  if (inCall) {
    const who = snap.active_call_apps.map((a) => a.display_name).join(" / ");
    title = `${who} 通话中（已压音 ${count} 项）· 点击展开操控台`;
  } else if (isDucking) {
    title = `通话已结束，即将恢复 ${count} 项音量 · 点击展开操控台`;
  } else if (isTest) {
    title = `测试压音中（${count} 项）· 点击展开操控台`;
  } else if (isPaused) {
    title = "VoxDuck 已暂停 · 点击展开操控台";
  } else {
    title = "VoxDuck 待机中 · 点击展开操控台 · 按住拖动贴边";
  }
  if (starOrb.title !== title) starOrb.title = title;
}

async function init() {
  render(await invoke<EngineSnapshot>("get_state"));
  await listen<EngineSnapshot>("voxduck://state", (event) => render(event.payload));
  await listen<{ docked: boolean; side: string }>("voxduck://pill-dock", (event) => {
    const { docked, side } = event.payload;
    document.body.classList.toggle("is-docked", docked);
    document.body.classList.toggle("side-right", side === "right");
    document.body.classList.toggle("side-left", side === "left");
  });
}

init();
