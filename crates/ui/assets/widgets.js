// The Widgets tab. Two places: the desktop, a picture of the screen on which the widgets are moved
// and changed, and the library to take them from.
(() => {
  "use strict";

  const S = {
    library: [], instances: [], places: {}, layouts: [], screens: [], broken: [],
    ownFonts: [], systemFonts: [], cities: [],
    mode: "desk", screen: null, sel: null, kind: "", set: "", query: "",
    added: 0, seen: 0, px: 1, panel: "", pictured: "",
  };
  const KINDS = ["clock", "calendar", "system", "media", "weather", "misc"];
  const el = (id) => document.getElementById(id);
  const t = (key, fallback, vars) =>
    typeof window.__frameT === "function" ? window.__frameT(key, fallback, vars) : fallback;
  const post = (payload) => {
    if (window.ipc && typeof window.ipc.postMessage === "function") window.ipc.postMessage(JSON.stringify(payload));
  };

  // Built from nodes, never from markup: names and labels come from files the user can edit.
  function node(tag, props, ...children) {
    const made = document.createElement(tag);
    for (const [key, value] of Object.entries(props || {})) {
      if (key === "class") made.className = value;
      else if (key === "text") made.textContent = value;
      else if (key.startsWith("on")) made.addEventListener(key.slice(2), value);
      else if (value !== false && value != null) made.setAttribute(key, value === true ? "" : value);
    }
    made.append(...children.filter(Boolean));
    return made;
  }
  const kindName = (kind) => ({
    clock: t("widgets.catClock", "Clocks"),
    calendar: t("widgets.catCalendar", "Calendar"),
    system: t("widgets.catSystem", "Computer"),
    media: t("widgets.catMedia", "Music"),
    weather: t("widgets.catWeather", "Weather"),
    misc: t("widgets.catMisc", "Other"),
  }[kind]);
  const kindOf = (w) => (KINDS.includes(w.category) ? w.category : "misc");
  // Widgets name their settings in English; common ones are known in the app's languages.
  const label = (text) => {
    const own = t(`widgets.l.${String(text).toLowerCase().replace(/[^a-z0-9]+/g, "-")}`, String(text));
    return own.charAt(0).toLocaleUpperCase(lang()) + own.slice(1);
  };
  // Built-in widgets have their names in the app's languages; the user's own keep theirs.
  const nameOf = (w) => (w.user ? w.name : t(`widgets.n.${w.id}`, w.name));
  const aboutOf = (w) => (w.user ? w.description : t(`widgets.d.${w.id}`, w.description));
  const setName = (set) => t(`widgets.s.${set.toLowerCase()}`, set);
  const widgetOf = (instance) => S.library.find((w) => w.id === instance.widget);
  const selected = () => S.instances.find((i) => i.id === S.sel);
  const screenNow = () => S.screens.find((s) => s.name === S.screen) || S.screens.find((s) => s.primary) || S.screens[0];
  const hash = (text) => {
    let h = 5381;
    for (let i = 0; i < text.length; i += 1) h = ((h * 33) ^ text.charCodeAt(i)) >>> 0;
    return h.toString(36);
  };
  const lang = () => document.documentElement.lang || "en";
  // The address changes with what is drawn, so that nothing else is fetched again.
  const shot = (w, scale) => `widget/${encodeURIComponent(w.id)}?s=${scale.toFixed(2)}&v=${S.seen}${lang()}${through(w)}`;
  const shotOf = (i, scale) =>
    `widget-instance/${encodeURIComponent(i.id)}?s=${scale.toFixed(2)}&v=${hash(i.widget + JSON.stringify(i.settings))}${S.seen}${lang()}${through(widgetOf(i), i)}`;
  // Where on the screen a widget with glass is, as shares of its size, for what is seen through it.
  // In the library each has a spot of its own.
  function through(w, i) {
    const s = screenNow();
    if (!w || !w.glass || !s) return "";
    const spot = parseInt(hash(w.id), 36);
    const p = i ? placeOf(i, s) : { x: s.width * (0.08 + (spot % 50) / 100), y: s.height * (0.08 + ((spot >> 6) % 45) / 100) };
    const [left, top] = i ? [s.left, s.top] : [0, 0];
    const at = [(left + p.x) / s.width, (top + p.y) / s.height, (i ? i.scale : 1) / s.width].map((v) => v.toFixed(6));
    return `&m=${encodeURIComponent(s.name)}&at=${at}&d=${S.desk || 0}`;
  }
  const dpr = () => Math.min(2, window.devicePixelRatio || 1);

  // Changes are shown at once and sent when the hand rests.
  let waiting = null;
  let timer = 0;
  function flush() {
    clearTimeout(timer);
    if (waiting) post(waiting);
    waiting = null;
  }
  function change(id, fields) {
    if (waiting && waiting.id !== id) flush();
    const settings = { ...(waiting && waiting.settings), ...fields.settings };
    waiting = { ...waiting, ...fields, cmd: "widgetChange", id };
    if (Object.keys(settings).length) waiting.settings = settings;
    clearTimeout(timer);
    timer = setTimeout(flush, 140);
  }

  // ---------------------------------------------------------------- the desktop

  function placeOf(i, screen) {
    const p = S.places[i.id];
    return p && p.monitor ? p : { monitor: screen.name, x: 16, y: 16 };
  }
  function onScreen(i, screen) {
    const p = S.places[i.id];
    if (!p) return screen.primary;
    return p.monitor === screen.name || (screen.primary && !S.screens.some((s) => s.name === p.monitor));
  }

  // The picture behind everything: a frame of the wallpaper that runs, as sharp as the screen.
  // Asked for anew when the tab opens, the screen is another or the wallpaper changes.
  function refreshPicture() {
    const screen = screenNow();
    if (!screen) return;
    S.pictured = screen.name;
    const show = (src, next) => {
      const img = new Image();
      img.onload = () => {
        if (S.pictured !== screen.name) return;
        el("view-widgets").style.setProperty("--desk", `url("${src}")`);
        S.desk = Date.now().toString(36);
        refreshGlass();
        readColours(img);
      };
      img.onerror = () => { if (next) show(next); };
      img.src = src;
    };
    // Where the wallpaper gives no frame, its preview has to do.
    const preview = window.__frameDeskPicture && window.__frameDeskPicture(screen.name);
    show(`widget-desk?m=${encodeURIComponent(screen.name)}&v=${Date.now().toString(36)}`, preview);
  }
  // What shows the wallpaper through itself is drawn again with another one.
  function refreshGlass() {
    for (const img of el("view-widgets").querySelectorAll("img[data-glass]")) {
      const w = S.library.find((o) => o.id === img.dataset.glass);
      if (w) showPicture(img, shot(w, Number(img.dataset.scale)));
    }
    renderStage();
  }
  const glassy = (w, scale) => (w.glass ? { "data-glass": w.id, "data-scale": scale } : {});
  let pictureTimers = [];
  // A new wallpaper needs a moment until it is there; a heavy scene needs a longer one.
  window.__frameWidgetsWallpaper = () => {
    if (!el("view-widgets").classList.contains("is-active")) return;
    pictureTimers.forEach(clearTimeout);
    pictureTimers = [900, 3500].map((ms) => setTimeout(refreshPicture, ms));
  };

  function fitStage() {
    const screen = screenNow();
    const room = el("wd-stage-room");
    if (!screen || !room.clientWidth) return;
    const px = Math.min((room.clientWidth - 40) / screen.width, (room.clientHeight - 40) / screen.height);
    S.px = Math.max(0.05, px);
    const stage = el("wd-stage");
    stage.style.width = `${Math.round(screen.width * S.px)}px`;
    stage.style.height = `${Math.round(screen.height * S.px)}px`;
    for (const item of stage.querySelectorAll(".wd-item")) placeItem(item);
  }

  function placeItem(item) {
    const i = S.instances.find((x) => x.id === item.dataset.id);
    const w = i && widgetOf(i);
    const screen = screenNow();
    if (!w || !screen) return;
    const p = placeOf(i, screen);
    item.style.left = `${(screen.left + p.x) * S.px}px`;
    item.style.top = `${(screen.top + p.y) * S.px}px`;
    item.style.width = `${w.size[0] * i.scale * S.px}px`;
    item.style.height = `${w.size[1] * i.scale * S.px}px`;
    item.firstChild.style.opacity = i.opacity;
    if (w.glass) {
      clearTimeout(glassTimers.get(i.id));
      glassTimers.set(i.id, setTimeout(() => { if (item.isConnected) showPicture(item.firstChild, shotOf(i, stageScale(i))); }, 90));
    }
  }
  const glassTimers = new Map();
  const stageScale = (i) => Math.ceil(Math.min(2, Math.max(0.3, i.scale * S.px * dpr() * 1.15)) * 5) / 5;

  // A new picture takes the old one's place only once it is there.
  function showPicture(img, src) {
    if (img.dataset.src === src) return;
    img.dataset.src = src;
    const next = new Image();
    next.onload = () => { if (img.dataset.src === src) img.src = src; };
    next.src = src;
  }

  function renderStage() {
    const screen = screenNow();
    if (!screen) return;
    const stage = el("wd-stage");
    const shown = S.instances.filter((i) => widgetOf(i) && onScreen(i, screen));
    const old = new Map([...stage.querySelectorAll(".wd-item")].map((n) => [n.dataset.id, n]));
    for (const i of shown) {
      let item = old.get(i.id);
      old.delete(i.id);
      if (!item) {
        item = node("div", { class: "wd-item", tabindex: "0", role: "button", "data-id": i.id },
          node("img", { alt: "", draggable: "false" }), node("span", { class: "wd-grip" }));
        item.addEventListener("pointerdown", startMove);
        item.addEventListener("keydown", moveByKey);
        item.addEventListener("focus", () => select(i.id));
        stage.append(item);
      }
      const w = widgetOf(i);
      item.setAttribute("aria-label", nameOf(w));
      item.classList.toggle("is-selected", i.id === S.sel);
      item.classList.toggle("is-off", !i.enabled);
      item.classList.toggle("is-locked", i.locked);
      // One with glass follows once it has its place.
      if (!w.glass || !item.firstChild.src) showPicture(item.firstChild, shotOf(i, stageScale(i)));
    }
    for (const gone of old.values()) gone.remove();
    el("wd-empty").hidden = S.instances.length > 0;
    fitStage();
  }

  function select(id) {
    if (S.sel === id) return;
    flush();
    S.sel = id;
    for (const item of el("wd-stage").querySelectorAll(".wd-item")) item.classList.toggle("is-selected", item.dataset.id === id);
    renderPanel();
  }

  // Pulls an edge onto the screen's and the other widgets' edges and middles near it.
  function snap(i, w, x, y, screen) {
    const [width, height] = [w.size[0] * i.scale, w.size[1] * i.scale];
    const near = 7 / S.px;
    const xs = [0, 16, screen.workWidth - width, screen.workWidth - width - 16, (screen.workWidth - width) / 2];
    const ys = [0, 16, screen.workHeight - height, screen.workHeight - height - 16, (screen.workHeight - height) / 2];
    for (const o of S.instances) {
      const ow = o.id !== i.id && widgetOf(o);
      if (!ow || !onScreen(o, screen)) continue;
      const p = placeOf(o, screen);
      const [a, b] = [ow.size[0] * o.scale, ow.size[1] * o.scale];
      xs.push(p.x, p.x + a - width, p.x + a + 16, p.x - 16 - width, p.x + (a - width) / 2);
      ys.push(p.y, p.y + b - height, p.y + b + 16, p.y - 16 - height, p.y + (b - height) / 2);
    }
    const best = (v, all) => all.reduce((k, c) => (Math.abs(c - v) < Math.abs(k - v) && Math.abs(c - v) < near ? c : k), v + near);
    const [sx, sy] = [best(x, xs), best(y, ys)];
    return [sx === x + near ? x : sx, sy === y + near ? y : sy];
  }

  function startMove(e) {
    const item = e.currentTarget;
    const i = S.instances.find((x) => x.id === item.dataset.id);
    if (!i || e.button !== 0) return;
    select(i.id);
    item.focus({ preventScroll: true });
    if (i.locked) return;
    const w = widgetOf(i);
    const screen = screenNow();
    const from = placeOf(i, screen);
    const grip = e.target.classList.contains("wd-grip");
    const [x0, y0, s0] = [e.clientX, e.clientY, i.scale];
    let moved = false;
    item.setPointerCapture(e.pointerId);
    const move = (m) => {
      const [dx, dy] = [(m.clientX - x0) / S.px, (m.clientY - y0) / S.px];
      if (!moved && Math.hypot(dx, dy) * S.px < 3) return;
      moved = true;
      if (grip) {
        const grown = Math.max((w.size[0] * s0 + dx) / w.size[0], (w.size[1] * s0 + dy) / w.size[1]);
        i.scale = Math.round(Math.min(3, Math.max(0.5, grown)) * 100) / 100;
        syncPanel(i);
      } else {
        let [x, y] = [from.x + dx, from.y + dy];
        if (!m.altKey) [x, y] = snap(i, w, x, y, screen);
        x = Math.min(screen.workWidth - 20, Math.max(20 - w.size[0] * i.scale, x));
        y = Math.min(screen.workHeight - 20, Math.max(0, y));
        S.places[i.id] = { monitor: screen.name, x, y };
      }
      placeItem(item);
    };
    const end = () => {
      item.removeEventListener("pointermove", move);
      item.removeEventListener("pointerup", end);
      item.removeEventListener("pointercancel", end);
      if (!moved) return;
      if (grip) change(i.id, { scale: i.scale });
      else sendPlace(i.id);
    };
    item.addEventListener("pointermove", move);
    item.addEventListener("pointerup", end);
    item.addEventListener("pointercancel", end);
  }

  const sendPlace = (id) => {
    const p = S.places[id];
    if (p) post({ cmd: "widgetMove", id, monitor: p.monitor, x: p.x, y: p.y });
  };

  let keyTimer = 0;
  function moveByKey(e) {
    const i = S.instances.find((x) => x.id === e.currentTarget.dataset.id);
    if (!i) return;
    if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
      e.preventDefault();
      const b = e.currentTarget.getBoundingClientRect();
      widgetMenu(i, b.left + b.width / 2, b.top + b.height / 2);
      return;
    }
    if (e.key === "Delete") {
      e.preventDefault();
      remove(i.id);
      return;
    }
    const step = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[e.key];
    if (!step || i.locked) return;
    e.preventDefault();
    const screen = screenNow();
    const p = placeOf(i, screen);
    const by = e.shiftKey ? 10 : 1;
    S.places[i.id] = { monitor: screen.name, x: Math.round(p.x) + step[0] * by, y: Math.round(p.y) + step[1] * by };
    placeItem(e.currentTarget);
    clearTimeout(keyTimer);
    keyTimer = setTimeout(() => sendPlace(i.id), 250);
  }

  let removed = null;
  let undoTimer = 0;
  function remove(id) {
    flush();
    const i = S.instances.find((x) => x.id === id);
    if (!i) return;
    removed = { instance: i, place: S.places[id] || null };
    if (S.sel === id) S.sel = null;
    post({ cmd: "widgetRemove", id });
    const w = widgetOf(i);
    const line = el("wd-undo");
    line.firstChild.textContent = t("widgets.removed", "{name} removed", { name: w ? nameOf(w) : i.widget });
    line.hidden = false;
    clearTimeout(undoTimer);
    undoTimer = setTimeout(() => { line.hidden = true; }, 9000);
  }
  function undo() {
    if (!removed) return;
    S.sel = removed.instance.id;
    post({ cmd: "widgetRestore", ...removed });
    removed = null;
    el("wd-undo").hidden = true;
  }

  // ------------------------------------------------------------------ the right button

  // `items`: [text, what to do, how it looks], or null for a line between them.
  function menuAt(x, y, items) {
    closePopover();
    const list = node("div", { class: "ctx-menu wd-menu", role: "menu" }, ...items.filter((i, n) => i || n).map((item) =>
      (item ? node("button", { class: `ctx-item${item[2] ? ` ${item[2]}` : ""}`, role: "menuitem", text: item[0], onclick: () => { closePopover(); item[1](); } })
        : node("div", { class: "ctx-sep" }))));
    document.body.append(list);
    open = list;
    const b = list.getBoundingClientRect();
    list.style.left = `${Math.max(6, Math.min(x, window.innerWidth - b.width - 6))}px`;
    list.style.top = `${Math.max(6, Math.min(y, window.innerHeight - b.height - 6))}px`;
    list.addEventListener("keydown", (e) => {
      const all = [...list.querySelectorAll("button")];
      const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
      if (!step) return;
      e.preventDefault();
      all[(all.indexOf(document.activeElement) + step + all.length) % all.length].focus();
    });
    list.querySelector("button").focus({ preventScroll: true });
  }

  function widgetMenu(i, x, y) {
    select(i.id);
    const w = widgetOf(i);
    const flip = (key, at) => () => {
      i[at] = !i[at];
      flush();
      post({ cmd: "widgetChange", id: i.id, [key]: i[at] });
      renderStage();
      renderPanel();
    };
    const put = (across) => () => {
      const screen = screenNow();
      const p = placeOf(i, screen);
      const middle = across ? { x: (screen.workWidth - w.size[0] * i.scale) / 2 } : { y: (screen.workHeight - w.size[1] * i.scale) / 2 };
      S.places[i.id] = { ...p, monitor: screen.name, ...middle };
      fitStage();
      sendPlace(i.id);
    };
    menuAt(x, y, [
      [t("widgets.duplicate", "Duplicate"), () => { flush(); post({ cmd: "widgetDuplicate", id: i.id }); }],
      [i.enabled ? t("widgets.hide", "Hide") : t("widgets.show", "Show on desktop"), flip("enabled", "enabled")],
      [i.locked ? t("widgets.unlock", "Unlock") : t("widgets.locked", "Lock in place"), flip("locked", "locked")],
      [t("widgets.onTop", "Keep on top of windows"), flip("topmost", "topmost"), i.topmost ? "is-on" : ""],
      null,
      ...(i.locked ? [] : [
        [t("widgets.centreAcross", "Centre across"), put(true)],
        [t("widgets.centreDown", "Centre down"), put(false)],
      ]),
      ...(i.scale === 1 ? [] : [[t("widgets.fullSize", "Size 100%"), () => { i.scale = 1; fitStage(); syncPanel(i); change(i.id, { scale: 1 }); }]]),
      null,
      [t("widgets.remove", "Remove"), () => remove(i.id), "is-danger"],
    ].filter((item, n, all) => item || (all[n - 1] && n > 0)));
  }

  function deskMenu(x, y) {
    menuAt(x, y, [
      [t("widgets.addWidgets", "Add widgets"), () => show("library")],
      ...(S.instances.length ? [[t("widgets.arrange", "Line them up"), () => post({ cmd: "widgetsArrange" })]] : []),
      null,
      [t("widgets.openFolder", "Widgets folder"), () => post({ cmd: "widgetsOpenFolder" })],
    ]);
  }

  // ---------------------------------------------------------------- the panel

  const row = (name, control, wide) =>
    node("div", { class: `wd-row${wide ? " is-wide" : ""}` }, node("span", { text: name }), control);

  function toggle(on, name, send) {
    const input = node("input", { type: "checkbox", "aria-label": name, onchange: (e) => send(e.target.checked) });
    input.checked = on;
    return node("label", { class: "win-toggle" }, input, node("span", { class: "win-toggle-track" }));
  }

  function slider(value, [min, max, step], write, send, id) {
    const out = node("output", { text: write(value) });
    const input = node("input", { type: "range", class: "win-slider", min, max, step, value, id });
    const fill = () => input.style.setProperty("--pct", `${((input.value - min) / (max - min)) * 100}%`);
    fill();
    input.addEventListener("input", () => {
      fill();
      out.textContent = write(Number(input.value));
      send(Number(input.value));
    });
    return node("div", { class: "wd-slide" }, input, out);
  }

  const percent = (v) => `${Math.round(v * 100)}%`;
  const isColour = (v) => /^#[0-9a-f]{6}([0-9a-f]{2})?$/i.test(v);

  function colour(value, name, send) {
    const text = isColour(value) ? value : "#ffffff";
    const pick = node("input", { type: "color", value: text.slice(0, 7), "aria-label": name });
    const chip = node("label", { class: "wd-chip" }, node("i"), pick);
    const hex = node("input", { type: "text", class: "wd-hex", value: text.slice(1, 7).toUpperCase(), maxlength: "7", spellcheck: "false", "aria-label": name });
    const solid = node("input", { type: "number", class: "wd-hex wd-solid", min: "0", max: "100", "aria-label": t("widgets.opacity", "Opacity"),
      value: text.length === 9 ? Math.round(parseInt(text.slice(7), 16) / 2.55) : 100 });
    const show = () => { chip.firstChild.style.background = pick.value; chip.firstChild.style.opacity = solid.value / 100; };
    const give = () => {
      const a = Math.min(100, Math.max(0, Number(solid.value) || 0));
      show();
      send(pick.value + (a >= 100 ? "" : Math.round(a * 2.55).toString(16).padStart(2, "0")));
    };
    pick.addEventListener("input", () => { hex.value = pick.value.slice(1).toUpperCase(); give(); });
    hex.addEventListener("change", () => {
      const typed = `#${hex.value.replace(/[^0-9a-f]/gi, "")}`;
      if (isColour(typed)) pick.value = typed.slice(0, 7);
      hex.value = pick.value.slice(1).toUpperCase();
      give();
    });
    solid.addEventListener("change", give);
    show();
    return node("div", { class: "wd-colour" }, chip, hex, solid, node("small", { text: "%" }));
  }

  // The app's own typefaces are fetched when the list is first opened.
  const loaded = new Set();
  function loadFont(name) {
    if (!S.ownFonts.includes(name) || loaded.has(name)) return;
    loaded.add(name);
    const face = new FontFace(name, `url("widget-font/${encodeURIComponent(name)}")`);
    face.load().then((f) => document.fonts.add(f)).catch(() => {});
  }

  function fontField(value, name, send) {
    loadFont(value);
    const open = node("button", { class: "wd-font", "aria-haspopup": "listbox", "aria-label": name });
    const show = (v) => { open.textContent = v; open.style.fontFamily = `"${v}"`; };
    show(value);
    open.addEventListener("click", () => {
      S.ownFonts.forEach(loadFont);
      const list = node("div", { class: "wd-fonts-list", role: "listbox" });
      const fill = (q) => {
        const match = (f) => f.toLowerCase().includes(q.toLowerCase());
        const option = (f) => {
          const made = node("button", { role: "option", text: f, "aria-selected": f === value ? "true" : "false",
            onclick: () => { value = f; show(f); send(f); closePopover(); open.focus(); } });
          made.style.fontFamily = `"${f}"`;
          return made;
        };
        const own = S.ownFonts.filter(match);
        const system = S.systemFonts.filter(match);
        list.replaceChildren(
          ...(own.length ? [node("h4", { text: t("widgets.ownFonts", "With frame-rust") }), ...own.map(option)] : []),
          ...(system.length ? [node("h4", { text: t("widgets.systemFonts", "On this computer") }), ...system.map(option)] : []));
      };
      const search = node("input", { type: "text", class: "wd-text", placeholder: t("widgets.findFont", "Find a font"), oninput: (e) => fill(e.target.value) });
      fill("");
      popover(open, search, list);
      search.focus();
      const at = list.querySelector('[aria-selected="true"]');
      if (at) at.scrollIntoView({ block: "center" });
    });
    return open;
  }

  function field(setting, value, send) {
    const name = label(setting.label || setting.key);
    const select = (options) => {
      const made = node("select", { class: "win-select", "aria-label": name, onchange: (e) => send(e.target.value) },
        ...options.map(([v, text]) => node("option", { value: v, text })));
      made.value = String(value);
      return made;
    };
    switch (setting.type) {
      case "color": return row(name, colour(String(value), name, send));
      case "toggle": return row(name, toggle(Boolean(value), name, send));
      case "choice": return row(name, select((setting.options || []).map((o) => [o, label(o)])));
      case "city": return row(name, select(S.cities.map((c) => [c, c])));
      case "font": return row(name, fontField(String(value), name, send));
      case "number": return row(name, slider(Number(value), [setting.min, setting.max, setting.step], String, send));
      default: {
        const long = String(setting.default).length > 24;
        const input = node(long ? "textarea" : "input", { class: "wd-text", maxlength: "500", rows: long ? "3" : null, "aria-label": name, oninput: (e) => send(e.target.value) });
        input.value = String(value);
        return row(name, input, long);
      }
    }
  }

  const section = (title, ...children) =>
    node("section", { class: "wd-section" }, title ? node("h3", { text: title }) : null, ...children);

  // A palette as the colours it consists of, side by side.
  function swatch(name, colours, on, onclick) {
    const made = node("button", { class: "wd-swatch", title: label(name), "aria-label": label(name), "aria-pressed": on ? "true" : "false", onclick });
    made.append(...colours.slice(0, 5).map((c) => { const s = node("i"); s.style.background = c; return s; }));
    return made;
  }

  function renderPanel() {
    const i = selected();
    const w = i && widgetOf(i);
    el("wd-panel").replaceChildren(...(w ? widgetPanel(i, w) : allPanel()));
    S.panel = w ? `${i.id}/${i.widget}` : "all";
    if (S.mode === "desk") el("wd-panel").scrollTop = 0;
  }

  // Values that also change on the stage follow it without the panel being made anew.
  function syncPanel(i) {
    const size = el("wd-size");
    if (size && document.activeElement !== size) {
      size.value = i.scale;
      size.style.setProperty("--pct", `${((i.scale - 0.5) / 2.5) * 100}%`);
      size.nextSibling.textContent = percent(i.scale);
    }
  }

  function widgetPanel(i, w) {
    const valueOf = (s) => (i.settings && i.settings[s.key] !== undefined ? i.settings[s.key] : s.default);
    const set = (values, again) => {
      i.settings = { ...i.settings, ...values };
      change(i.id, { settings: values });
      if (again) { flush(); renderPanel(); }
    };
    const others = S.library.filter((o) => kindOf(o) === kindOf(w));
    const thumb = (o) => {
      const scale = Math.min(1, 150 / o.size[0], 96 / o.size[1]) * dpr();
      return node("img", { src: shot(o, scale), alt: "", loading: "lazy", draggable: "false", ...glassy(o, scale) });
    };
    const strip = node("div", { class: "wd-strip" }, ...others.map((o) =>
      node("button", {
        class: `wd-look${o.id === w.id ? " is-now" : ""}`, title: nameOf(o), "aria-label": nameOf(o),
        onclick: () => { if (o.id !== i.widget) { flush(); post({ cmd: "widgetSwap", id: i.id, widget: o.id }); } },
      }, thumb(o))));
    requestAnimationFrame(() => {
      const now = strip.querySelector(".is-now");
      if (now) strip.scrollLeft = now.offsetLeft - strip.clientWidth / 2 + now.offsetWidth / 2;
    });
    const colours = w.settings.filter((s) => s.type === "color");
    const rest = w.settings.filter((s) => s.type !== "color");
    const palettes = (w.palettes || []).map((p) => {
      const list = colours.map((s) => p.values[s.key]).filter(isColour);
      const on = Object.entries(p.values).every(([k, v]) => {
        const s = w.settings.find((x) => x.key === k);
        return s && String(valueOf(s)).toLowerCase() === String(v).toLowerCase();
      });
      return swatch(p.name, list, on, () => set(p.values, true));
    });
    return [
      node("header", { class: "wd-head" },
        node("div", {}, node("h2", { text: nameOf(w) }), node("p", { text: aboutOf(w) })),
        toggle(i.enabled, t("widgets.show", "Show on desktop"), (on) => { i.enabled = on; change(i.id, { enabled: on }); renderStage(); })),
      section(t("widgets.designs", "Design"), strip),
      colours.length ? section(t("widgets.colours", "Colours"),
        palettes.length ? node("div", { class: "wd-swatches" }, ...palettes) : null,
        ...colours.map((s) => field(s, valueOf(s), (v) => set({ [s.key]: v })))) : null,
      rest.length ? section(t("widgets.details", "Details"), ...rest.map((s) => field(s, valueOf(s), (v) => set({ [s.key]: v }))),
        w.category === "weather" ? node("p", { class: "wd-small", text: t("widgets.weatherSource", "Weather data by Open-Meteo.com (CC BY 4.0).") }) : null) : null,
      section(t("widgets.onDesktop", "On the desktop"),
        row(t("widgets.size", "Size"), slider(i.scale, [0.5, 3, 0.05], percent, (v) => { i.scale = v; fitStage(); change(i.id, { scale: v }); }, "wd-size")),
        row(t("widgets.opacity", "Opacity"), slider(i.opacity, [0.1, 1, 0.05], percent, (v) => { i.opacity = v; fitStage(); change(i.id, { opacity: v }); })),
        S.screens.length > 1 ? row(t("inspector.display", "Display"), screenSelect(placeOf(i, screenNow()).monitor, (name) => {
          S.places[i.id] = { monitor: name, x: 40, y: 40 };
          sendPlace(i.id);
          S.screen = name;
          renderBar();
          renderStage();
        })) : null,
        row(t("widgets.hover", "Under the pointer"), (() => {
          const made = node("select", { class: "win-select", onchange: (e) => { i.hover = e.target.value; change(i.id, { hover: i.hover }); } },
            node("option", { value: "stay", text: t("widgets.hoverStay", "Stays") }),
            node("option", { value: "fade", text: t("widgets.hoverFade", "Turns faint") }),
            node("option", { value: "hide", text: t("widgets.hoverHide", "Hides") }));
          made.value = i.hover || "stay";
          return made;
        })()),
        ...[["locked", t("widgets.locked", "Lock in place")], ["topmost", t("widgets.onTop", "Keep on top of windows")], ["clickThrough", t("widgets.clickThrough", "Click what is behind it")]].map(([key, name]) => {
          const at = key === "clickThrough" ? "click_through" : key;
          return row(name, toggle(Boolean(i[at]), name, (on) => { i[at] = on; change(i.id, { [key]: on }); renderStage(); }));
        })),
      node("footer", { class: "wd-foot" },
        node("button", { class: "win-btn", text: t("widgets.duplicate", "Duplicate"), onclick: () => { flush(); post({ cmd: "widgetDuplicate", id: i.id }); } }),
        node("button", { class: "win-btn", text: t("widgets.resetSettings", "Original look"), onclick: () => { flush(); i.settings = {}; post({ cmd: "widgetChange", id: i.id, resetSettings: true }); renderPanel(); } }),
        node("button", { class: "win-btn is-danger", text: t("widgets.remove", "Remove"), onclick: () => remove(i.id) })),
    ].filter(Boolean);
  }

  // Colours that go with the picture on the desktop: its strongest hue, light and dark.
  let fromPicture = [];
  function readColours(img) {
    const c = document.createElement("canvas");
    [c.width, c.height] = [64, 40];
    const g = c.getContext("2d", { willReadFrequently: true });
    g.drawImage(img, 0, 0, 64, 40);
    const data = g.getImageData(0, 0, 64, 40).data;
    const hues = Array.from({ length: 24 }, () => [0, 0]);
    let light = 0;
    for (let p = 0; p < data.length; p += 4) {
      const [r, gr, b] = [data[p] / 255, data[p + 1] / 255, data[p + 2] / 255];
      const [hi, lo] = [Math.max(r, gr, b), Math.min(r, gr, b)];
      light += r * 0.3 + gr * 0.59 + b * 0.11;
      if (hi - lo < 0.12) continue;
      const h = (hi === r ? (gr - b) / (hi - lo) + 6 : hi === gr ? (b - r) / (hi - lo) + 2 : (r - gr) / (hi - lo) + 4) * 60 % 360;
      const slot = hues[Math.floor(h / 15) % 24];
      slot[0] += (hi - lo) * hi;
      slot[1] = h;
    }
    light /= data.length / 4;
    const main = hues.slice().sort((a, b) => b[0] - a[0])[0];
    const hex = (h, s, l) => {
      const f = (n) => {
        const k = (n + h / 30) % 12;
        const v = l - s * Math.min(l, 1 - l) * Math.max(-1, Math.min(k - 3, 9 - k, 1));
        return Math.round(v * 255).toString(16).padStart(2, "0");
      };
      return `#${f(0)}${f(8)}${f(4)}`;
    };
    const h = main[0] > 4 ? main[1] : 40;
    const pairs = [
      [hex(h, 0.3, 0.96), hex(h, 0.8, 0.7)],
      [hex(h, 0.3, 0.96), hex((h + 180) % 360, 0.8, 0.68)],
      [hex(h, 0.5, 0.12), hex(h, 0.75, 0.32)],
    ];
    fromPicture = light > 0.62 ? [pairs[2], pairs[0], pairs[1]] : pairs;
    if (S.panel === "all" && !el("wd-panel").contains(document.activeElement)) renderPanel();
  }

  function allPanel() {
    if (!S.instances.length) {
      return [node("div", { class: "wd-nothing" }, node("p", { text: t("widgets.pickHint", "Widgets you add appear on the picture of your desktop. Select one there to change how it looks.") }))];
    }
    const all = (settings) => {
      for (const i of S.instances) {
        const w = widgetOf(i);
        // On a dial or a sheet of paper the wallpaper's colours would be lost.
        if (!w || !w.onWallpaper) continue;
        const known = new Set(w.settings.map((s) => s.key));
        for (const [k, v] of Object.entries(settings)) if (known.has(k)) i.settings = { ...i.settings, [k]: v };
      }
      post({ cmd: "widgetsChange", settings });
      renderStage();
    };
    const plain = [["#ffffff", "#ffffff"], ["#16181d", "#16181d"], ["#ffffff", "#ffc21a"], ["#16181d", "#c8321e"]];
    const pairs = (list) => node("div", { class: "wd-swatches" }, ...list.map((p) => swatch(p.join(" "), p, false, () => all({ text: p[0], accent: p[1] }))));
    const name = node("input", { type: "text", class: "wd-text", maxlength: "60", placeholder: t("widgets.layoutName", "Name for this arrangement"), id: "wd-layout-name" });
    const save = () => { if (name.value.trim()) post({ cmd: "widgetLayoutSave", name: name.value }); };
    name.addEventListener("keydown", (e) => { if (e.key === "Enter") save(); });
    const locked = S.instances.every((i) => i.locked);
    return [
      node("header", { class: "wd-head" }, node("div", {}, node("h2", { text: t("widgets.all", "All widgets") }),
        node("p", { text: t("widgets.allHint", "Select a widget to change only that one.") }))),
      !S.instances.some((i) => (widgetOf(i) || {}).onWallpaper) ? null : section(t("widgets.lettering", "Lettering on the wallpaper"),
        fromPicture.length ? node("p", { class: "wd-small", text: t("widgets.fromPicture", "From your wallpaper") }) : null,
        fromPicture.length ? pairs(fromPicture) : null,
        node("p", { class: "wd-small", text: t("widgets.plain", "Plain") }), pairs(plain)),
      section(t("widgets.onDesktop", "On the desktop"),
        row(t("widgets.opacity", "Opacity"), slider(S.instances[0].opacity, [0.1, 1, 0.05], percent, (v) => {
          for (const i of S.instances) i.opacity = v;
          fitStage();
          clearTimeout(timer);
          timer = setTimeout(() => post({ cmd: "widgetsChange", opacity: v }), 200);
        })),
        row(t("widgets.locked", "Lock in place"), toggle(locked, t("widgets.locked", "Lock in place"), (on) => {
          for (const i of S.instances) i.locked = on;
          post({ cmd: "widgetsChange", locked: on });
          renderStage();
        }))),
      section(t("widgets.layouts", "Saved arrangements"),
        ...S.layouts.map((l) => node("div", { class: "wd-layout" }, node("span", { text: l }),
          node("button", { class: "win-btn", text: t("widgets.layoutLoad", "Use"), onclick: () => { S.sel = null; post({ cmd: "widgetLayoutLoad", name: l }); } }),
          node("button", { class: "win-btn is-danger", text: t("widgets.remove", "Remove"), onclick: () => post({ cmd: "widgetLayoutRemove", name: l }) }))),
        node("div", { class: "wd-layout" }, name, node("button", { class: "win-btn", text: t("common.save", "Save"), onclick: save }))),
    ].filter(Boolean);
  }

  // ---------------------------------------------------------------- the library

  function add(ids, tag) {
    const screen = screenNow();
    post({ cmd: "widgetsAdd", widgets: ids, monitor: screen ? screen.name : null });
    S.added += ids.length;
    renderBar();
    if (!tag) return;
    const before = tag.textContent;
    tag.textContent = t("widgets.added", "Added");
    setTimeout(() => { tag.textContent = before; }, 1400);
  }

  function renderRail() {
    const count = (f) => S.library.filter(f).length;
    const item = (name, n, on, pick) =>
      node("button", { class: on ? "is-active" : "", "aria-current": on ? "true" : null, onclick: () => { pick(); renderLibrary(); el("wd-wall").scrollTop = 0; } },
        node("span", { text: name }), node("small", { text: String(n) }));
    const sets = [...new Set(S.library.map((w) => w.set).filter(Boolean))].sort((a, b) => setName(a).localeCompare(setName(b)));
    const mine = count((w) => w.user);
    el("wd-rail").replaceChildren(
      item(t("widgets.catAll", "Everything"), S.library.length, !S.kind && !S.set, () => { S.kind = S.set = ""; }),
      ...KINDS.filter((k) => count((w) => kindOf(w) === k)).map((k) =>
        item(kindName(k), count((w) => kindOf(w) === k), S.kind === k, () => { S.kind = k; S.set = ""; })),
      node("h3", { text: t("widgets.sets", "Sets") }),
      ...sets.map((s) => item(setName(s), count((w) => w.set === s), S.set === s, () => { S.set = s; S.kind = ""; })),
      mine ? item(t("widgets.yours", "Yours"), mine, S.set === "\u0000", () => { S.set = "\u0000"; S.kind = ""; }) : "");
  }

  function piece(w) {
    // To one scale, so that small ones look small; only the largest give way.
    const z = Math.min(0.66, 400 / w.size[0], 300 / w.size[1]);
    const tag = node("span", { class: "wd-tag" }, node("b", { text: nameOf(w) }), node("em", { text: t("widgets.add", "Add") }));
    const made = node("button", { class: "wd-piece", "aria-label": `${t("widgets.add", "Add")}: ${nameOf(w)}`, title: aboutOf(w), onclick: () => add([w.id], tag.lastChild) },
      node("img", { src: shot(w, z * dpr()), alt: "", loading: "lazy", draggable: "false", ...glassy(w, z * dpr()), width: Math.round(w.size[0] * z), height: Math.round(w.size[1] * z) }), tag);
    return made;
  }

  function renderLibrary() {
    renderRail();
    const q = S.query.trim().toLowerCase();
    const shown = S.library.filter((w) =>
      (!S.kind || kindOf(w) === S.kind)
      && (!S.set || (S.set === "\u0000" ? w.user : w.set === S.set))
      && (!q || [w.name, w.description, w.set, setName(w.set || ""), aboutOf(w), kindName(kindOf(w)), nameOf(w)].join(" ").toLowerCase().includes(q)));
    const order = (a, b) => KINDS.indexOf(kindOf(a)) - KINDS.indexOf(kindOf(b)) || nameOf(a).localeCompare(nameOf(b));
    const groups = new Map();
    for (const w of shown.sort(order)) {
      const name = S.kind || q ? "" : w.set || t("widgets.yours", "Yours");
      if (!groups.has(name)) groups.set(name, []);
      groups.get(name).push(w);
    }
    const wall = el("wd-wall");
    wall.replaceChildren(...[...groups].sort(([a], [b]) => setName(a).localeCompare(setName(b))).map(([name, list]) => {
      const board = node("div", { class: "wd-board" }, ...list.map(piece));
      return node("section", {},
        name ? node("header", {}, node("h2", { text: setName(name) }),
          node("button", { class: "win-btn", text: t("widgets.addSet", "Add the whole set"), onclick: (e) => add(list.map((w) => w.id), e.currentTarget) })) : null,
        board);
    }));
    if (!shown.length) wall.append(node("p", { class: "wd-none", text: t("widgets.noMatch", "No widget by that name.") }));
    if (S.broken.length) {
      wall.append(node("div", { class: "wd-broken" },
        node("strong", { text: t("widgets.broken", "Some widgets in your folder could not be read:") }),
        ...S.broken.map((b) => node("p", { text: `${b.id}: ${b.error}` }))));
    }
  }

  // ---------------------------------------------------------------- around them

  let open = null;
  function closePopover() {
    if (open) open.remove();
    open = null;
  }
  function popover(anchor, ...children) {
    closePopover();
    open = node("div", { class: "wd-pop" }, ...children);
    document.body.append(open);
    const a = anchor.getBoundingClientRect();
    const height = Math.min(380, window.innerHeight - 24);
    open.style.height = `${height}px`;
    open.style.left = `${Math.max(8, Math.min(a.right - 260, window.innerWidth - 268))}px`;
    open.style.top = `${Math.max(8, Math.min(a.bottom + 4, window.innerHeight - height - 12))}px`;
  }
  document.addEventListener("pointerdown", (e) => { if (open && !open.contains(e.target)) closePopover(); }, true);
  document.addEventListener("keydown", (e) => { if (open && e.key === "Escape") { e.stopPropagation(); closePopover(); } }, true);

  function screenSelect(value, send) {
    const made = node("select", { class: "win-select", "aria-label": t("inspector.display", "Display"), onchange: (e) => send(e.target.value) },
      ...S.screens.map((s, n) => node("option", { value: s.name, text: `${t("displays.display", "Display")} ${n + 1}` })));
    made.value = value;
    return made;
  }

  function renderBar() {
    const desk = S.mode === "desk";
    el("wd-desk-bar").hidden = !desk;
    el("wd-lib-bar").hidden = desk;
    for (const [id, on] of [["wd-go-desk", desk], ["wd-go-library", !desk]]) {
      el(id).classList.toggle("is-active", on);
      el(id).setAttribute("aria-selected", on ? "true" : "false");
    }
    el("wd-see").hidden = !S.added;
    const screen = screenNow();
    el("wd-screen").replaceChildren(...(S.screens.length > 1 && screen
      ? [screenSelect(screen.name, (name) => { S.screen = name; S.sel = null; renderStage(); renderPanel(); refreshPicture(); })] : []));
    el("wd-arrange").hidden = !S.instances.length;
    el("wd-added").textContent = S.added ? t("widgets.addedCount", "{count} added", { count: S.added }) : "";
  }

  function show(mode) {
    flush();
    closePopover();
    S.mode = mode;
    S.added = 0;
    const desk = mode === "desk";
    el("wd-stage-room").hidden = el("wd-panel").hidden = el("wd-split").hidden = !desk;
    el("wd-lib").hidden = desk;
    render();
    if (!desk) el("wd-search").focus();
  }

  function render() {
    renderBar();
    if (S.mode === "library") {
      renderLibrary();
    } else {
      renderStage();
      const i = selected();
      const now = i ? `${i.id}/${i.widget}` : "all";
      // Not while a hand is on it: that would close the colour picker or lose the cursor.
      if (S.panel !== now || now === "all" || !el("wd-panel").contains(document.activeElement)) renderPanel();
    }
  }

  window.__frameReceiveWidgets = function (state) {
    const before = new Set(S.instances.map((i) => i.id));
    for (const key of ["library", "broken", "ownFonts", "systemFonts", "cities"]) if (state[key]) S[key] = state[key];
    if (state.library) S.seen += 1;
    // What is still waiting to be sent is newer than what came.
    const mine = waiting && S.instances.find((i) => i.id === waiting.id);
    S.instances = (state.instances || []).map((i) => (mine && i.id === mine.id ? mine : i));
    S.places = state.places || {};
    S.layouts = state.layouts || [];
    S.screens = state.screens || [];
    if (S.sel && !selected()) S.sel = null;
    const fresh = S.instances.filter((i) => !before.has(i.id));
    if (S.mode === "desk" && before.size && fresh.length === 1) S.sel = fresh[0].id;
    // Only Windows answers, so the tab stays hidden elsewhere.
    for (const tab of document.querySelectorAll('[data-view="widgets"]')) tab.hidden = false;
    el("nav-widget-count").textContent = String(S.instances.length);
    if (el("view-widgets").classList.contains("is-active")) {
      if (screenNow() && S.pictured !== screenNow().name) refreshPicture();
      if (S.mode === "library" && !state.library) renderBar();
      else render();
    }
  };

  window.__frameWidgetsOpened = () => {
    refreshPicture();
    render();
    // The folder and the desktop may have changed since.
    post({ cmd: "widgetsState" });
  };
  window.__frameWidgetsRedraw = () => { S.panel = ""; if (el("view-widgets").classList.contains("is-active")) render(); };

  el("wd-open-library").addEventListener("click", () => show("library"));
  el("wd-empty-add").addEventListener("click", () => show("library"));
  el("wd-see").addEventListener("click", () => show("desk"));
  el("wd-go-desk").addEventListener("click", () => { if (S.mode !== "desk") show("desk"); });
  el("wd-go-library").addEventListener("click", () => { if (S.mode !== "library") show("library"); });
  el("wd-undo").lastElementChild.addEventListener("click", undo);
  document.addEventListener("keydown", (e) => {
    if (!el("view-widgets").classList.contains("is-active") || open) return;
    const writing = /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement.tagName);
    if (e.key === "Escape" && S.mode === "library") show("desk");
    if (e.ctrlKey && e.key.toLowerCase() === "z" && !writing && removed) { e.preventDefault(); undo(); }
  });
  el("wd-stage-room").addEventListener("contextmenu", (e) => {
    e.preventDefault();
    const item = e.target.closest(".wd-item");
    const i = item && S.instances.find((x) => x.id === item.dataset.id);
    if (i) widgetMenu(i, e.clientX, e.clientY);
    else deskMenu(e.clientX, e.clientY);
  });

  // The panel is as wide as its user likes; a double click gives back the usual width.
  const WIDTH_KEY = "frame.widgets.panelWidth";
  const setWidth = (width, keep) => {
    const most = Math.max(300, Math.min(760, window.innerWidth - 420));
    const now = width ? Math.round(Math.min(most, Math.max(300, width))) : 0;
    el("wd-panel").style.width = now ? `${now}px` : "";
    if (!keep) return;
    try { localStorage.setItem(WIDTH_KEY, String(now)); } catch (_) { /* kept until the window closes */ }
  };
  try { setWidth(Number(localStorage.getItem(WIDTH_KEY)) || 0); } catch (_) { /* the usual width */ }
  const split = el("wd-split");
  const outward = () => (document.documentElement.dir === "rtl" ? 1 : -1);
  split.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    split.setPointerCapture(e.pointerId);
    split.classList.add("is-held");
    const [from, width] = [e.clientX, el("wd-panel").offsetWidth];
    const move = (m) => setWidth(width + (m.clientX - from) * outward());
    const end = () => {
      split.removeEventListener("pointermove", move);
      split.removeEventListener("pointerup", end);
      split.removeEventListener("pointercancel", end);
      split.classList.remove("is-held");
      setWidth(el("wd-panel").offsetWidth, true);
    };
    split.addEventListener("pointermove", move);
    split.addEventListener("pointerup", end);
    split.addEventListener("pointercancel", end);
  });
  split.addEventListener("dblclick", () => setWidth(0, true));
  split.addEventListener("keydown", (e) => {
    const step = { ArrowLeft: -20, ArrowRight: 20 }[e.key];
    if (step) { e.preventDefault(); setWidth(el("wd-panel").offsetWidth + step * outward(), true); }
  });
  el("wd-arrange").addEventListener("click", () => post({ cmd: "widgetsArrange" }));
  el("wd-folder").addEventListener("click", () => post({ cmd: "widgetsOpenFolder" }));
  el("wd-search").addEventListener("input", (e) => { S.query = e.target.value; renderLibrary(); });
  el("wd-stage-room").addEventListener("pointerdown", (e) => { if (!e.target.closest(".wd-item")) select(null); });
  new ResizeObserver(() => { if (S.mode === "desk") fitStage(); }).observe(el("wd-stage-room"));
  post({ cmd: "widgetsState" });
})();
