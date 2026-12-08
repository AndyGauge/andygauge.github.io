// Page behaviour: mobile menu, theme switch, nav shadow, card entrances, and the hero's
// code-typing terminal. No dependencies.

(function () {
  "use strict";

  const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  // Mobile menu
  const toggle = document.querySelector(".nav__toggle");
  const links = document.getElementById("nav-links");
  if (toggle && links) {
    const setOpen = (open) => {
      links.classList.toggle("is-open", open);
      toggle.setAttribute("aria-expanded", String(open));
    };
    toggle.addEventListener("click", () => setOpen(!links.classList.contains("is-open")));
    links.addEventListener("click", (e) => {
      if (e.target.closest("a")) setOpen(false);
    });
  }

  // Light/dark switch (the scheme itself is applied by the script in head.html)
  const themeToggle = document.querySelector(".nav__theme");
  if (themeToggle && window.setTheme) {
    const label = () => {
      const next = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
      themeToggle.setAttribute("aria-label", `Switch to ${next} mode`);
      return next;
    };
    themeToggle.addEventListener("click", () => window.setTheme(label()));
    document.addEventListener("themechange", label);
    label();
    themeToggle.hidden = false;
  }

  // Nav shadow once the page has scrolled
  const nav = document.getElementById("nav");
  if (nav) {
    const onScroll = () => nav.classList.toggle("is-scrolled", window.scrollY > 40);
    window.addEventListener("scroll", onScroll, { passive: true });
    onScroll();
  }

  // Cards rise in as they enter the viewport
  if (!reduceMotion && "IntersectionObserver" in window) {
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.isIntersecting) {
            entry.target.classList.add("is-visible");
            observer.unobserve(entry.target);
          }
        }
      },
      { rootMargin: "0px 0px -40px 0px", threshold: 0.08 }
    );
    for (const el of document.querySelectorAll("main .card, .role, .timeline__item")) {
      const top = el.getBoundingClientRect().top;
      if (top > window.innerHeight) {
        el.classList.add("reveal");
        observer.observe(el);
      }
    }
  }

  // Hero terminal: type a generated snippet line by line, hold, clear, repeat.
  // Each finished line drips ink from the terminal's bottom edge, under the
  // cursor. Inside the box it would be hidden by the box's backdrop blur.
  window.addEventListener("DOMContentLoaded", () => {
    const out = document.getElementById("typed-text");
    if (!out || !window.CodeGen) return;
    const box = out.parentElement;
    const cursor = box.querySelector(".hero__cursor");

    const drip = () => {
      if (!cursor) return;
      const c = cursor.getBoundingClientRect();
      const b = box.getBoundingClientRect();
      if (b.bottom < 0 || b.top > window.innerHeight) return;
      const x = Math.min(Math.max(c.left, b.left + 12), b.right - 12);
      window.dispatchEvent(new CustomEvent("drip", { detail: { x, y: b.bottom + 2 } }));
    };

    if (reduceMotion) {
      out.textContent = window.CodeGen.generate().join("\n");
      return;
    }

    const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
    (async function loop() {
      for (;;) {
        out.textContent = "";
        const lines = window.CodeGen.generate();
        for (let i = 0; i < lines.length; i++) {
          if (i > 0) out.textContent += "\n";
          for (const ch of lines[i]) {
            out.textContent += ch;
            box.scrollTop = box.scrollHeight;
            await sleep(ch === " " ? 18 : 28 + Math.random() * 40);
          }
          drip();
          await sleep(180);
        }
        await sleep(2600);
      }
    })();
  });

  // Each code block gets a toolbar above its <pre>: the language, a Link
  // anchor to the block's own id (updates the URL), a Source link to where
  // the snippet comes from (a fence's `source=<url>`), and Copy.
  window.addEventListener("DOMContentLoaded", () => {
    for (const block of document.querySelectorAll(".prose .code")) {
      const pre = block.querySelector("pre");
      if (!pre) continue;

      const bar = document.createElement("div");
      bar.className = "code__bar";

      const language = block.dataset.lang || "";
      const lang = document.createElement("span");
      lang.className = "code__lang";
      lang.textContent = language === "text" ? "" : language;
      bar.append(lang);

      // Clicking the anchor puts the block's id in the URL, so the address
      // bar always links to the code being read.
      if (block.id) {
        const anchor = document.createElement("a");
        anchor.className = "code__btn";
        anchor.href = `#${block.id}`;
        anchor.innerHTML = '<i class="fas fa-link" aria-hidden="true"></i> <span>Link</span>';
        anchor.title = "Link to this code";
        bar.append(anchor);
      }

      if (block.dataset.source) {
        const link = document.createElement("a");
        link.className = "code__btn";
        link.href = block.dataset.source;
        link.target = "_blank";
        link.rel = "noopener";
        link.title = block.dataset.source;
        link.innerHTML = '<i class="fas fa-code" aria-hidden="true"></i> <span>Source</span>';
        link.setAttribute("aria-label", "Source (opens in a new tab)");
        bar.append(link);
      }

      const copy = document.createElement("button");
      copy.type = "button";
      copy.className = "code__btn";
      copy.innerHTML = '<i class="fas fa-copy" aria-hidden="true"></i> <span>Copy</span>';
      const label = copy.querySelector("span");
      const status = document.createElement("span");
      status.className = "code__status";
      status.setAttribute("role", "status");
      bar.append(copy, status);
      block.insertBefore(bar, pre);

      // Copy as plain text. The Clipboard API can be refused (no permission, an
      // insecure origin), so fall back to selecting it and execCommand.
      let timer = 0;
      copy.addEventListener("click", async () => {
        let ok = false;
        try {
          await navigator.clipboard.writeText(pre.textContent);
          ok = true;
        } catch {
          const range = document.createRange();
          range.selectNodeContents(pre);
          const selection = window.getSelection();
          selection.removeAllRanges();
          selection.addRange(range);
          ok = document.execCommand("copy");
          if (ok) selection.removeAllRanges(); // otherwise leave it selected to copy by hand
        }
        label.textContent = ok ? "Copied" : "Selected";
        status.textContent = ok ? "Code copied to the clipboard" : "Couldn't copy. The code is selected; copy it with your keyboard.";
        copy.classList.toggle("is-copied", ok);
        clearTimeout(timer);
        timer = setTimeout(() => {
          label.textContent = "Copy";
          status.textContent = "";
          copy.classList.remove("is-copied");
        }, 1800);
      });
    }
  });

  // Collapsible blocks (`<details id>`) keep their state in the URL: opening one
  // puts its id in the address bar, closing it takes it out, and a link to the
  // block, or to anything inside it such as a code block, opens it first.
  const details = document.querySelectorAll("details[id]");
  const setHash = (hash) => {
    try {
      history.replaceState(null, "", hash || location.pathname + location.search);
    } catch {
      // history can be unavailable (sandboxed frames); the block still works.
    }
  };
  details.forEach((d) => {
    d.addEventListener("toggle", () => {
      if (d.open) setHash(`#${d.id}`);
      else if (location.hash === `#${d.id}`) setHash("");
    });
  });
  const openForHash = (scroll) => {
    let target = null;
    try {
      target = location.hash.length > 1 && document.getElementById(decodeURIComponent(location.hash.slice(1)));
    } catch {
      // a malformed escape in the hash: nothing to open
    }
    if (!target) return;
    let opened = false;
    for (let d = target.closest("details"); d; d = d.parentElement && d.parentElement.closest("details")) {
      if (!d.open) {
        d.open = true;
        opened = true;
      }
    }
    if (opened && scroll) target.scrollIntoView({ behavior: reduceMotion ? "auto" : "smooth" });
  };
  openForHash(true);
  window.addEventListener("hashchange", () => openForHash(true));
})();
