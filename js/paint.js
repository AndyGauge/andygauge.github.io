// Starts the WebGPU ink layer (crates/canvas, compiled to /pkg/) and feeds it
// browser events. Moving the pointer uncovers the matrix; clicking drops ink.
// Without WebGPU, or with reduced motion requested, the page keeps its CSS
// wash and this does nothing.

const canvas = document.getElementById("paint");
const reduceMotion = matchMedia("(prefers-reduced-motion: reduce)");
// Set by the colour-scheme script in head.html before this runs.
const isDark = () => document.documentElement.dataset.theme === "dark";

// Temporary debug readout, upper left: which quality level the ink is running
// at, whether the machine chose it (auto) or you did, and live fps. Click it
// to cycle the override: auto, 2x, 1x, 0.5x, 0.35x, off, back to auto.
// It shows only while dev tools look open. Browsers don't say, so this is a
// guess: a window much bigger than its viewport (docked tools), or a console
// that evaluates a logged getter (Chrome/Edge, docked or not). Undocked
// Safari/Firefox tools can't be seen; `?ink-debug` in the URL pins it on for
// the tab session.
const readout = document.createElement("button");
readout.type = "button";
readout.id = "ink-readout";
readout.style.cssText =
  "position:fixed;top:6px;left:6px;z-index:2147483647;padding:2px 8px;font:600 11px/1.6 ui-monospace,monospace;" +
  "color:var(--text);background:var(--surface-strong);border:1px solid var(--border);border-radius:99px;cursor:pointer";
readout.title = "Click to cycle the ink quality override";
readout.hidden = true;
let consoleOpen = false;
const probe = new Error();
Object.defineProperty(probe, "stack", { get: () => ((consoleOpen = true), "") });
const pinned = () => {
  try {
    if (new URLSearchParams(location.search).has("ink-debug")) sessionStorage.setItem("ink-debug", "1");
    return sessionStorage.getItem("ink-debug") === "1";
  } catch {
    return false;
  }
};
const devtoolsOpen = () => {
  consoleOpen = false;
  console.debug(probe); // only evaluates `stack` when the console is open
  const docked = outerWidth - innerWidth > 160 || outerHeight - innerHeight > 260;
  return pinned() || consoleOpen || docked;
};
const syncReadout = () => (readout.hidden = !devtoolsOpen());
setInterval(syncReadout, 1000);
addEventListener("resize", syncReadout);
syncReadout();
document.addEventListener("DOMContentLoaded", () => document.body.append(readout));
const showStatus = (text) => (readout.textContent = text);

async function boot() {
  if (!canvas) return showStatus("ink: no canvas");
  if (!navigator.gpu) return showStatus("ink: off (no WebGPU)");
  if (reduceMotion.matches) return showStatus("ink: off (reduced motion)");

  // Quality ladder: canvas pixels per CSS pixel, best first. A machine starts
  // at the top and steps down while it can't keep up (see the speed check
  // below); past the last rung the ink layer turns off and the CSS wash stays.
  // The level lasts for the tab's session, so each page doesn't repeat the
  // slow start.
  const RATIOS = [2, 1, 0.5, 0.35];
  const OFF = RATIOS.length;
  const read = (key) => {
    try {
      return sessionStorage.getItem(key);
    } catch {
      return null;
    }
  };
  const write = (key, value) => {
    try {
      sessionStorage.setItem(key, value);
    } catch {}
  };
  const clamp = (n) => Math.min(Math.max(Number(n) || 0, 0), OFF);
  // `override` is null while the machine chooses (auto), else a fixed level.
  let override = read("ink-override") === null ? null : clamp(read("ink-override"));
  let level = override ?? clamp(read("ink-level"));
  const ratioAt = (l) => Math.min(devicePixelRatio || 1, RATIOS[l]);
  const dpr = () => ratioAt(level);
  const sizeCanvas = () => {
    const ratio = dpr();
    canvas.width = Math.max(1, Math.round(canvas.clientWidth * ratio));
    canvas.height = Math.max(1, Math.round(canvas.clientHeight * ratio));
  };
  sizeCanvas();

  let painter;
  try {
    const wasm = await import("/pkg/canvas.js");
    await wasm.default();
    painter = await wasm.start(canvas, isDark(), dpr());
  } catch (err) {
    console.info("ink layer unavailable:", err);
    return;
  }
  const real = painter;
  const noop = new Proxy({}, { get: () => () => {} }); // listeners keep calling it; nothing to draw
  // Below full quality the page's backdrop blur goes too (see .ink-flat in site.css).
  const flatten = () => document.documentElement.classList.toggle("ink-flat", level >= 1);
  flatten();
  if (level >= OFF) painter = noop;
  else document.documentElement.classList.add("gpu");

  const w = () => innerWidth;
  const h = () => innerHeight;

  new ResizeObserver(() => {
    sizeCanvas();
    painter.resize(canvas.width, canvas.height, dpr());
  }).observe(canvas);
  document.addEventListener("themechange", () => painter.set_dark(isDark()));

  addEventListener("pointermove", (e) => painter.pointer_move(e.clientX, e.clientY, w(), h()), { passive: true });
  document.documentElement.addEventListener("pointerleave", () => painter.pointer_leave());
  addEventListener("pointerdown", (e) => {
    painter.drop_ink(e.clientX, e.clientY, w(), h(), 1.0);
    // Remember where a link was clicked so the next page blooms from the same spot.
    if (e.target.closest("a[href]")) {
      try {
        sessionStorage.setItem("ink-from", JSON.stringify([e.clientX / w(), e.clientY / h()]));
      } catch {}
    }
  });
  addEventListener("ink", (e) => painter.drop_ink(e.detail.x, e.detail.y, w(), h(), 0.35));
  addEventListener("drip", (e) => painter.drip(e.detail.x, e.detail.y, w(), h(), 1.0));

  let lastY = scrollY;
  addEventListener(
    "scroll",
    () => {
      painter.scroll(scrollY - lastY, h());
      lastY = scrollY;
    },
    { passive: true }
  );

  // Opening bloom: from the last clicked link, else from the page title.
  let from = null;
  try {
    from = JSON.parse(sessionStorage.getItem("ink-from"));
    sessionStorage.removeItem("ink-from");
  } catch {}
  if (Array.isArray(from)) {
    painter.drop_ink(from[0] * w(), from[1] * h(), w(), h(), 1.0);
  } else {
    const title = document.querySelector(".hero__title, .post__title, h1");
    const r = title ? title.getBoundingClientRect() : { left: w() / 2, top: h() / 3, width: 0, height: 0 };
    painter.drop_ink(r.left + r.width / 2, r.top + r.height / 2, w(), h(), 1.2);
  }

  // Speed check. After a short warm-up (and again after each step down, which
  // reallocates the textures), time a run of frames. Median slower than
  // ~40 fps: step down a rung. On the last rung, slower than ~30 fps: turn the
  // ink off. Fast GPUs never trip this, frames from a hidden tab (huge gaps)
  // don't count, and it only ever goes down, so a slow moment can't flip-flop.
  // A manual override switches the check off.
  const WARMUP_MS = 800;
  const SAMPLES = 60;
  const SLOW_MS = 25;
  const UNUSABLE_MS = 33;
  const fresh = () => ({ start: 0, prev: 0, deltas: [] });
  let timing = override === null ? fresh() : null;
  let running = false;

  // Move to a level: resize the canvas, or turn the ink off or back on.
  const apply = (next) => {
    const wasOff = level >= OFF;
    level = next;
    flatten();
    if (level >= OFF) {
      document.documentElement.classList.remove("gpu");
      painter = noop;
      return;
    }
    painter = real;
    document.documentElement.classList.add("gpu");
    sizeCanvas();
    real.resize(canvas.width, canvas.height, dpr());
    if (wasOff || !running) start();
  };

  const stepDown = () => {
    if (level >= RATIOS.length - 1) {
      apply(OFF);
    } else {
      const before = dpr();
      let next = level;
      do next++;
      while (next < RATIOS.length - 1 && ratioAt(next) === before); // skip rungs that change nothing here
      apply(next);
      timing = fresh();
    }
    write("ink-level", String(level));
  };

  const checkSpeed = (now) => {
    if (!timing.start) timing.start = now;
    if (timing.prev && now - timing.start > WARMUP_MS && now - timing.prev < 250) timing.deltas.push(now - timing.prev);
    timing.prev = now;
    if (timing.deltas.length < SAMPLES) return;
    const median = timing.deltas.sort((a, b) => a - b)[SAMPLES >> 1];
    const last = level === RATIOS.length - 1;
    if (median > (last ? UNUSABLE_MS : SLOW_MS)) stepDown();
    else timing = null; // fast enough here; stop measuring
  };

  let frames = 0;
  const frame = (now) => {
    if (level >= OFF) {
      running = false; // ink turned off
      return;
    }
    frames++;
    if (timing) checkSpeed(now);
    painter.frame(now);
    requestAnimationFrame(frame);
  };
  const start = () => {
    running = true;
    requestAnimationFrame(frame);
  };
  if (level < OFF) start();

  // Readout, refreshed twice a second.
  let sampled = performance.now();
  const refresh = () => {
    const now = performance.now();
    const fps = Math.round((frames * 1000) / (now - sampled));
    frames = 0;
    sampled = now;
    const mode = override === null ? "auto" : "manual";
    const where = level >= OFF ? "off" : `${ratioAt(level)}x`;
    const flat = level >= 1 ? " · no blur" : "";
    showStatus(`ink ${where} · ${mode}${flat}${level >= OFF ? "" : ` · ${fps} fps`}`);
  };
  setInterval(refresh, 500);
  refresh();

  // Click: auto, then each level, then off, then auto again.
  readout.addEventListener("click", () => {
    override = override === null ? 0 : override + 1 > OFF ? null : override + 1;
    if (override === null) {
      try {
        sessionStorage.removeItem("ink-override");
      } catch {}
      timing = fresh();
      apply(0); // auto starts at the top and measures again
    } else {
      write("ink-override", String(override));
      timing = null;
      apply(override);
    }
    refresh();
  });
}

boot();
