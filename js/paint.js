// Starts the WebGPU ink layer (crates/canvas, compiled to /pkg/) and feeds it
// browser events. Moving the pointer uncovers the matrix; clicking drops ink.
// Without WebGPU, or with reduced motion requested, the page keeps its CSS
// wash and this does nothing.

const canvas = document.getElementById("paint");
const reduceMotion = matchMedia("(prefers-reduced-motion: reduce)");
// Set by the colour-scheme script in head.html before this runs.
const isDark = () => document.documentElement.dataset.theme === "dark";

async function boot() {
  if (!canvas || !navigator.gpu || reduceMotion.matches) return;

  // Quality ladder: canvas pixels per CSS pixel, best first. A machine starts
  // at the top and steps down while it can't keep up (see the speed check
  // below); past the last rung the ink layer turns off and the CSS wash stays.
  // The level lasts for the tab's session, so each page doesn't repeat the
  // slow start.
  const RATIOS = [2, 1, 0.5, 0.35];
  const OFF = RATIOS.length;
  let level = 0;
  try {
    level = Math.min(Math.max(Number(sessionStorage.getItem("ink-level")) || 0, 0), OFF);
  } catch {}
  if (level >= OFF) return;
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
  document.documentElement.classList.add("gpu");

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
  const WARMUP_MS = 800;
  const SAMPLES = 60;
  const SLOW_MS = 25;
  const UNUSABLE_MS = 33;
  let timing = { start: 0, prev: 0, deltas: [] };

  const remember = () => {
    try {
      sessionStorage.setItem("ink-level", String(level));
    } catch {}
  };

  const stepDown = () => {
    if (level >= RATIOS.length - 1) {
      level = OFF;
      document.documentElement.classList.remove("gpu");
      painter = new Proxy({}, { get: () => () => {} }); // listeners keep calling it; nothing to draw
    } else {
      const before = dpr();
      do level++;
      while (level < RATIOS.length - 1 && ratioAt(level) === before); // skip rungs that change nothing here
      sizeCanvas();
      painter.resize(canvas.width, canvas.height, dpr());
      timing = { start: 0, prev: 0, deltas: [] };
    }
    remember();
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

  const frame = (now) => {
    if (level >= OFF) return; // ink turned off
    if (timing) checkSpeed(now);
    painter.frame(now);
    requestAnimationFrame(frame);
  };
  requestAnimationFrame(frame);
}

boot();
