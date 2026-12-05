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

  // Code blocks that scroll sideways (long lines in a narrow float) open in a
  // centred panel on click or when scrolled sideways, growing out of where
  // they sit on the page.
  window.addEventListener("DOMContentLoaded", () => {
    const blocks = [...document.querySelectorAll(".prose .code")];
    if (!blocks.length) return;

    const mark = () => {
      for (const block of blocks) {
        const pre = block.querySelector("pre");
        const overflowing = pre && pre.scrollWidth > pre.clientWidth + 1;
        block.classList.toggle("code--expandable", overflowing);
        // The pre itself takes focus (tabindex="0" from markdown.rs), so keyboard
        // users can scroll it, and Enter or Space opens it. Not role="button": that
        // would hide the code from screen readers behind the button's name.
        if (overflowing) pre.setAttribute("aria-description", "Press Enter to expand");
        else if (pre) pre.removeAttribute("aria-description");
      }
    };
    mark();
    window.addEventListener("resize", mark);

    const dialog = document.createElement("dialog");
    dialog.className = "code-viewer";
    // A bar above the code holds the controls, so they never cover a line.
    dialog.innerHTML =
      '<div class="code-viewer__bar">' +
      '<span class="code-viewer__lang"></span>' +
      '<a class="code-viewer__source" target="_blank" rel="noopener" hidden><i class="fas fa-code" aria-hidden="true"></i></a>' +
      '<button type="button" class="code-viewer__copy"><i class="fas fa-copy" aria-hidden="true"></i> <span>Copy</span></button>' +
      '<button type="button" class="code-viewer__close" aria-label="Close"><i class="fas fa-xmark" aria-hidden="true"></i></button>' +
      "</div>" +
      '<div class="code-viewer__body"></div>' +
      '<span class="code-viewer__status" role="status"></span>';
    document.body.appendChild(dialog);
    const body = dialog.querySelector(".code-viewer__body");
    const lang = dialog.querySelector(".code-viewer__lang");
    const sourceLink = dialog.querySelector(".code-viewer__source");
    const copyButton = dialog.querySelector(".code-viewer__copy");
    const copyLabel = copyButton.querySelector("span");
    const status = dialog.querySelector(".code-viewer__status");
    let source = null;

    // Copy the code as plain text. The Clipboard API can be refused (no
    // permission, an insecure origin), so fall back to selecting it and execCommand.
    let copiedTimer = 0;
    copyButton.addEventListener("click", async () => {
      const pre = body.querySelector("pre");
      if (!pre) return;
      const text = pre.textContent;
      let ok = false;
      try {
        await navigator.clipboard.writeText(text);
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
      copyLabel.textContent = ok ? "Copied" : "Selected";
      status.textContent = ok ? "Code copied to the clipboard" : "Couldn't copy. The code is selected; copy it with your keyboard.";
      copyButton.classList.toggle("is-copied", ok);
      clearTimeout(copiedTimer);
      copiedTimer = setTimeout(() => {
        copyLabel.textContent = "Copy";
        status.textContent = "";
        copyButton.classList.remove("is-copied");
      }, 1800);
    });

    // Animate between the block's spot on the page and the centred panel.
    const morph = (from, to, reverse) => {
      if (reduceMotion || !dialog.animate) return Promise.resolve();
      const dx = from.left + from.width / 2 - (to.left + to.width / 2);
      const dy = from.top + from.height / 2 - (to.top + to.height / 2);
      const small = `translate(${dx}px, ${dy}px) scale(${from.width / to.width}, ${from.height / to.height})`;
      const frames = [{ transform: small, opacity: 0.6 }, { transform: "none", opacity: 1 }];
      return dialog.animate(reverse ? frames.reverse() : frames, {
        duration: 280,
        easing: "cubic-bezier(0.2, 0.7, 0.2, 1)",
      }).finished;
    };

    // The open block lives in the URL (#<block id>, from markdown.rs). Opening
    // adds a history entry, so Back closes it; closing removes the hash; a
    // shared link opens the block on arrival.
    const blockFor = (hash) => {
      const el = hash.length > 1 && document.getElementById(decodeURIComponent(hash.slice(1)));
      return el && blocks.includes(el) ? el : null;
    };

    const open = (block, { push = true } = {}) => {
      source = block;
      if (push && block.id && location.hash !== `#${block.id}`) {
        history.pushState({ codeViewer: block.id }, "", `#${block.id}`);
      }
      const language = block.dataset.lang || "";
      lang.textContent = language === "text" ? "" : language;
      // A fence's `source=<url>` (markdown.rs) links to where the snippet comes from.
      const origin = block.dataset.source;
      sourceLink.hidden = !origin;
      if (origin) {
        sourceLink.href = origin;
        sourceLink.title = `Source: ${origin}`;
        sourceLink.setAttribute("aria-label", "View source (opens in a new tab)");
      }
      body.replaceChildren(block.cloneNode(true));
      body.firstChild.classList.remove("code--expandable");
      body.firstChild.removeAttribute("id"); // the page's block keeps it
      body.querySelector("pre").removeAttribute("aria-description");
      dialog.showModal();
      morph(block.getBoundingClientRect(), dialog.getBoundingClientRect(), false);
    };

    let closing = false;
    const dismiss = async () => {
      if (!dialog.open || closing) return;
      closing = true;
      if (source) await morph(source.getBoundingClientRect(), dialog.getBoundingClientRect(), true);
      dialog.close();
      closing = false;
    };
    const close = () => {
      if (!dialog.open || closing) return;
      // Opened here: step back past our history entry; popstate then dismisses.
      if (source && history.state?.codeViewer === source.id) return history.back();
      // Opened from a link: drop the hash without leaving a Back step behind.
      if (source && location.hash === `#${source.id}`) history.replaceState(null, "", location.pathname + location.search);
      dismiss();
    };

    addEventListener("popstate", async () => {
      const block = blockFor(location.hash);
      if (dialog.open && block !== source) await dismiss();
      if (block && !dialog.open) open(block, { push: false });
    });
    const linked = blockFor(location.hash);
    if (linked) open(linked, { push: false });

    // Scrolling a block sideways opens it too: sideways wheel/trackpad,
    // Shift+wheel, dragging its scrollbar, or a horizontal swipe. Vertical page
    // scrolling passes straight through.
    for (const block of blocks) {
      const pre = block.querySelector("pre");
      if (!pre) continue;
      const expandable = () => block.classList.contains("code--expandable") && !dialog.open;
      pre.addEventListener(
        "wheel",
        (e) => {
          const sideways = Math.abs(e.deltaX) > Math.abs(e.deltaY) || (e.shiftKey && e.deltaY !== 0);
          if (sideways && expandable()) {
            e.preventDefault(); // also stops the browser's swipe-to-go-back
            open(block);
          }
        },
        { passive: false }
      );
      pre.addEventListener(
        "scroll",
        () => {
          if (pre.scrollLeft > 4 && expandable()) {
            pre.scrollLeft = 0;
            open(block);
          }
        },
        { passive: true }
      );
    }

    for (const block of blocks) {
      block.addEventListener("click", () => {
        if (block.classList.contains("code--expandable") && !window.getSelection().toString()) open(block);
      });
      block.addEventListener("keydown", (e) => {
        if (block.classList.contains("code--expandable") && (e.key === "Enter" || e.key === " ")) {
          e.preventDefault();
          open(block);
        }
      });
    }
    dialog.querySelector(".code-viewer__close").addEventListener("click", close);
    dialog.addEventListener("click", (e) => {
      if (e.target === dialog) close(); // the backdrop
    });
    dialog.addEventListener("cancel", (e) => {
      e.preventDefault(); // Escape: animate out instead of vanishing
      close();
    });
    dialog.addEventListener("close", () => source && source.querySelector("pre").focus());
  });
})();
