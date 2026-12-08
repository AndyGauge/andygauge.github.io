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

  // Full device resolution (up to 2x) unless this machine proved too slow
  // for it. The verdict lasts for the tab's session, so each page doesn't
  // repeat the slow start.
  const store = {
    get: () => { try { return sessionStorage.getItem("ink-low") === "1"; } catch { return false; } },
    set: () => { try { sessionStorage.setItem("ink-low", "1"); } catch {} },
  };
  let low = store.get();
  const dpr = () => Math.min(devicePixelRatio || 1, low ? 1 : 2);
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

  // Lower-powered GPUs (an Intel laptop on a Retina screen) can't fill a
  // 2x canvas every frame. After a short warm-up, time a run of frames; if
  // the median is slower than ~40 fps, drop to 1x. Fast GPUs never trip this,
  // and frames from a hidden tab (huge gaps) don't count.
  const WARMUP_MS = 1000;
  const SAMPLES = 60;
  const SLOW_MS = 25;
  let start = 0;
  let prev = 0;
  let deltas = low || devicePixelRatio <= 1 ? null : [];
  const checkSpeed = (now) => {
    if (!start) start = now;
    if (prev && now - start > WARMUP_MS && now - prev < 250) deltas.push(now - prev);
    prev = now;
    if (deltas.length < SAMPLES) return;
    const median = deltas.sort((a, b) => a - b)[SAMPLES >> 1];
    deltas = null;
    if (median > SLOW_MS) {
      low = true;
      store.set();
      sizeCanvas();
      painter.resize(canvas.width, canvas.height, dpr());
    }
  };

  const frame = (now) => {
    if (deltas) checkSpeed(now);
    painter.frame(now);
    requestAnimationFrame(frame);
  };
  requestAnimationFrame(frame);
}

boot();
