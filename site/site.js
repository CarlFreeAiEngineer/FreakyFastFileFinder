// FreakyFastFileFinder.com. No library. The page is complete without this file.
// Jobs: the monument (the letters F4 filled with 490,452 real file names, which answer
// every keystroke), the recordings' tabs, the right download for this system, entrances.
(() => {
  const $ = s => document.querySelector(s);
  const root = document.documentElement;
  root.classList.add("js");
  if (/Windows/i.test(navigator.userAgent)) root.classList.add("win");
  const calm = matchMedia("(prefers-reduced-motion: reduce)").matches;

  // ---- Entrances: the parts of each section rise once, a little apart.
  if ("IntersectionObserver" in window) {
    const io = new IntersectionObserver(es => {
      for (const e of es) if (e.isIntersecting) { e.target.classList.add("in"); io.unobserve(e.target); }
    }, { rootMargin: "0px 0px -6% 0px" });
    let last = null, n = 0;
    const sel = ".under, .why > h2, .why .lede > *, .why .runin > *, .show .plate, .show .words > *, .uses > h2, .module > *, " +
      ".figures h2, .figures dl > div, .figures .note, .figures .how > p, .thanks .facts, .thanks .statement > *, " +
      ".limits h2, .limits li, .faq h2, .answers > *, .foot .cols > *, .foot .name";
    for (const el of document.querySelectorAll(sel)) {
      n = el.parentElement === last ? n + 1 : 0;
      last = el.parentElement;
      el.style.setProperty("--d", Math.min(n, 6) * 70 + "ms");
      el.classList.add("rise");
      io.observe(el);
    }
  }

  // ---- The recordings: play only in view; the tabs swap Mac and Windows.
  const clips = [...document.querySelectorAll("video[data-play-in-view]")];
  const show = $(".show");
  let active = clips[0];
  if (clips[1]) clips[1].hidden = true;
  for (const v of clips) {
    if (calm || !("IntersectionObserver" in window)) { v.controls = true; continue; }
    new IntersectionObserver(es => {
      for (const e of es) (e.isIntersecting && v === active) ? v.play().catch(() => { v.controls = true; }) : v.pause();
    }, { threshold: 0.35 }).observe(v);
  }
  for (const b of document.querySelectorAll(".tabs button")) b.addEventListener("click", () => {
    for (const o of document.querySelectorAll(".tabs button")) o.setAttribute("aria-pressed", o === b);
    active = document.getElementById(b.dataset.clip);
    for (const v of clips) { v.hidden = v !== active; if (v !== active) v.pause(); }
    show.classList.toggle("is-win", b.dataset.clip === "clip-win");
    if (!calm) active.play().catch(() => { active.controls = true; });
  });

  // ---- The monument.
  const cv = $("#wall"), box = $(".monument"), q = $("#q"), rows = $("#rows"), count = $("#count");
  if (!cv || !q) return;
  const ctx = cv.getContext("2d");
  const css = getComputedStyle(root);
  const INK = "#efefef", DIM = "#8f8f8f", SURF = "#1d1d1d", RED = css.getPropertyValue("--accent").trim() || "#b11226";
  let W = 0, H = 0, dpr = 1, fs = 13, rh = 17, glyph = null, spans = [];
  let names = null, lower = null, parent = null, total = 0;
  let idle = [], hits = [], top = [], word = "", found = 0, ms = 0, born = 0, visible = true, raf = 0, lastPaint = 0;
  const widths = new Map();
  const wOf = s => { let w = widths.get(s); if (w === undefined) { w = ctx.measureText(s).width; widths.set(s, w); } return w; };

  // Fit the letters to the box, and find, for every row of text, the runs that lie inside them.
  function fit() {
    const r = box.getBoundingClientRect();
    if (!r.width || !r.height) return;
    dpr = Math.min(window.devicePixelRatio || 1, 2);
    W = Math.round(r.width); H = Math.round(r.height);
    cv.width = W * dpr; cv.height = H * dpr;
    fs = W < 640 ? 10.5 : 13; rh = W < 640 ? 13 : 17;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.font = "900 100px Chivo, Arial, sans-serif";
    const m = ctx.measureText("F4");
    const gw = m.actualBoundingBoxLeft + m.actualBoundingBoxRight, gh = m.actualBoundingBoxAscent + m.actualBoundingBoxDescent;
    const k = Math.min(W / gw, H / gh);
    glyph = { size: 100 * k, x: (W - gw * k) / 2 + m.actualBoundingBoxLeft * k, y: (H - gh * k) / 2 + m.actualBoundingBoxAscent * k, w: gw * k, h: gh * k, top: (H - gh * k) / 2, left: (W - gw * k) / 2 };
    // The mask at 1 pixel per CSS pixel, read once.
    const o = document.createElement("canvas"); o.width = W; o.height = H;
    const c = o.getContext("2d"); c.font = `900 ${glyph.size}px Chivo, Arial, sans-serif`; c.fillText("F4", glyph.x, glyph.y);
    const d = c.getImageData(0, 0, W, H).data;
    spans = [];
    for (let y = glyph.top + rh * 0.5; y < glyph.top + glyph.h - 2; y += rh) {
      const yy = Math.round(y), row = []; let s = -1;
      for (let x = 0; x <= W; x++) {
        const inside = x < W && d[(yy * W + x) * 4 + 3] > 127;
        if (inside && s < 0) s = x;
        if (!inside && s >= 0) { if (x - s > 30) row.push([s + 5, x - 5]); s = -1; }
      }
      spans.push({ y: y + fs * 0.36, row });
    }
    ctx.font = `400 ${fs}px Chivo, Arial, sans-serif`;
    widths.clear();
    box.classList.add("live");
    layIdle();
    paint(performance.now());
  }

  // Idle: one ribbon of names per row, drifting. Rows alternate direction.
  function layIdle() {
    idle = [];
    if (!names || !glyph) return;
    ctx.font = `400 ${fs}px Chivo, Arial, sans-serif`;
    widths.clear();
    let i = Math.floor(Math.random() * (total - 60000));
    for (let r = 0; r < spans.length; r++) {
      const list = []; let w = 0;
      while (w < glyph.w + 400) {
        const s = names[i = (i + 1 + (r % 3)) % total];
        if (s.length < 4 || s.length > 34 || s.endsWith("/")) continue;
        const ww = wOf(s) + 16; list.push([s, w]); w += ww;
      }
      idle.push({ list, w, v: (r % 2 ? -1 : 1) * (5 + (r * 7) % 9) });
    }
  }

  function paint(now) {
    if (!glyph) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, W, H);
    ctx.globalCompositeOperation = "source-over";
    ctx.textBaseline = "alphabetic";
    if (names) {
      ctx.font = `400 ${fs}px Chivo, Arial, sans-serif`;
      if (word) {
        // The answer: matching names laid into the letters, the matched part on crimson.
        // Each run inside a letter takes the next names that fit it; a name too long for a
        // narrow run waits for a wider one.
        const wait = hits.slice();
        for (const { y, row } of spans) for (const [a, b] of row) {
          let x = a;
          for (let k = 0; k < wait.length && b - x > 36; ) {
            const i = wait[k], s = names[i], w = wOf(s);
            if (x + w > b) { k++; continue; }
            wait.splice(k, 1);
            const at = lower[i].indexOf(word), wp = wOf(s.slice(0, at)), wm = wOf(s.slice(at, at + word.length));
            ctx.fillStyle = RED; ctx.fillRect(x + wp - 1, y - fs * 0.86, wm + 2, fs * 1.18);
            ctx.fillStyle = INK; ctx.fillText(s, x, y);
            x += w + 14;
          }
          if (!wait.length) break;
        }
      } else {
        const t = calm ? 0 : (now - born) / 1000;
        ctx.fillStyle = DIM;
        for (let r = 0; r < idle.length; r++) {
          const { list, w, v } = idle[r], y = spans[r].y;
          const fade = calm ? 1 : Math.max(0, Math.min(1, t * 2.2 - r * 0.045));
          if (!fade) continue;
          ctx.globalAlpha = fade;
          let off = ((t * v) % w + w) % w;
          for (const [s, x0] of list) {
            let x = glyph.left + x0 - off;
            if (x < glyph.left - 300) x += w;
            if (x < glyph.left + glyph.w) ctx.fillText(s, x, y);
          }
        }
        ctx.globalAlpha = 1;
      }
    }
    // Keep only what lies inside the letters, then lay the letters' own tone behind it.
    ctx.font = `900 ${glyph.size}px Chivo, Arial, sans-serif`;
    ctx.globalCompositeOperation = "destination-in";
    ctx.fillStyle = "#000"; ctx.fillText("F4", glyph.x, glyph.y);
    ctx.globalCompositeOperation = "destination-over";
    ctx.fillStyle = SURF; ctx.fillText("F4", glyph.x, glyph.y);
    ctx.globalCompositeOperation = "source-over";
  }

  function loop(now) {
    raf = 0;
    if (!visible || word || calm || !names) return;
    if (now - lastPaint > 32) { paint(now); lastPaint = now; }
    raf = requestAnimationFrame(loop);
  }
  const wake = () => { if (!raf && visible && !word && !calm && names) raf = requestAnimationFrame(loop); };

  // ---- The names. names.txt.gz: one line per entry, depth first: one character for the
  // depth (code 48 + depth), the name, and "/" if it is a folder (site/tools/demo_names.py).
  const fmt = n => n.toLocaleString("en-US");
  const esc = s => s.replace(/[&<>"]/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
  const idleLine = () => `<b>${fmt(total)} names, all ready.</b> Type a few letters and watch the letters answer.`;
  function folder(i) {
    const p = [];
    for (let j = parent[i]; j >= 0; j = parent[j]) p.push(names[j]);
    return p.reverse().join("") || "/";
  }

  async function load() {
    count.textContent = "Fetching 490,452 real file names (0.9 MB) ...";
    const r = await fetch("/demo/names.txt.gz");
    const text = await new Response(r.body.pipeThrough(new DecompressionStream("gzip"))).text();
    const lines = text.split("\n");
    if (!lines[lines.length - 1]) lines.pop();
    total = lines.length;
    names = new Array(total); lower = new Array(total); parent = new Int32Array(total);
    const stack = [];
    for (let i = 0; i < total; i++) {
      const d = lines[i].charCodeAt(0) - 48, name = lines[i].slice(1);
      names[i] = name; lower[i] = name.toLowerCase();
      parent[i] = d ? stack[d - 1] : -1;
      stack[d] = i;
    }
    q.disabled = false;
    rows.innerHTML = "";
    count.innerHTML = idleLine();
    born = performance.now();
    layIdle();
    if (q.value) search(); else { paint(born); wake(); ghost(); }
  }

  function search() {
    const words = q.value.toLowerCase().split(/\s+/).filter(Boolean);
    if (!words.length) { word = ""; hits = []; rows.innerHTML = ""; count.innerHTML = idleLine(); born = performance.now() - 2000; paint(performance.now()); wake(); return; }
    const t0 = performance.now();
    const w0 = words[0], rest = words.slice(1);
    hits = []; found = 0; top = [];
    const once = new Set();
    scan: for (let i = 0; i < total; i++) {
      const s = lower[i];
      if (s.indexOf(w0) < 0) continue;
      for (const w of rest) if (s.indexOf(w) < 0) continue scan;
      found++;
      if (top.length < 3) top.push(i);
      // For the letters: each name once, however many files share it.
      if (hits.length < 900 && !once.has(s)) { once.add(s); hits.push(i); }
    }
    ms = performance.now() - t0;
    word = w0;
    paint(performance.now());
    rows.innerHTML = top.map(i => {
      const name = names[i], at = lower[i].indexOf(w0);
      return `<li><span class="n">${esc(name.slice(0, at))}<mark>${esc(name.slice(at, at + w0.length))}</mark>${esc(name.slice(at + w0.length))}</span> <span class="p">${esc(folder(i))}</span></li>`;
    }).join("");
    count.innerHTML = `<b>${fmt(found)} of ${fmt(total)} names in ${ms.toFixed(1)} milliseconds.</b> Every name checked, in your browser. The app does this across every disk you own.`;
  }
  q.addEventListener("input", () => { if (names) search(); });

  // ---- Until the visitor types, the box types for itself, so the letters are seen answering.
  let ghosting = false, ghostTimer = 0;
  const TRY = ["wallpaper", ".plist", "ssh", "font", "python"];
  function ghost() {
    if (calm || ghosting) return;
    ghosting = true;
    let w = 0, n = 0, back = false;
    const step = () => {
      if (!ghosting) return;
      const s = TRY[w % TRY.length];
      if (!back) { n++; q.value = s.slice(0, n); search(); if (n >= s.length) { back = true; return void (ghostTimer = setTimeout(step, 2600)); } return void (ghostTimer = setTimeout(step, 150 + Math.random() * 90)); }
      n--; q.value = s.slice(0, n); search();
      if (n <= 0) { back = false; w++; return void (ghostTimer = setTimeout(step, 2200)); }
      ghostTimer = setTimeout(step, 45);
    };
    ghostTimer = setTimeout(step, 2400);
  }
  const stopGhost = () => { if (!ghosting) return; ghosting = false; clearTimeout(ghostTimer); q.value = ""; if (names) search(); };
  q.addEventListener("focus", stopGhost);
  q.addEventListener("pointerdown", stopGhost);
  q.addEventListener("keydown", stopGhost);

  // ---- The monument is heavy: it shrinks a little as the first screen leaves.
  const hero = $(".hero");
  if (!calm) addEventListener("scroll", () => {
    const p = Math.max(0, Math.min(1, scrollY / (hero.offsetHeight || 1)));
    box.style.transform = `scale(${1 - 0.07 * p})`;
  }, { passive: true });
  if ("IntersectionObserver" in window) new IntersectionObserver(es => { visible = es[0].isIntersecting; wake(); }).observe(box);

  let rt = 0;
  addEventListener("resize", () => { clearTimeout(rt); rt = setTimeout(fit, 120); });
  const begin = () => {
    fit();
    if (!("DecompressionStream" in window)) { count.textContent = "This browser cannot unpack the file names. The recording below shows the same thing."; return; }
    q.placeholder = "Loading the file names ...";
    load().then(() => { q.placeholder = "Try: wallpaper, .plist, ssh"; }).catch(() => { count.textContent = "The file names could not be loaded. The recording below shows the same thing."; });
  };
  (document.fonts && document.fonts.load ? document.fonts.load("900 100px Chivo").then(() => document.fonts.load("400 13px Chivo")) : Promise.resolve()).then(begin, begin);
})();
