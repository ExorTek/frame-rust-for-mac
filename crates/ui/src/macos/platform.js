/* macOS parts of the manager page (ADR 0009): Steam Workshop downloads, the settings sidebar
 * with instant saves, the per-app rule picker and the update wording. The macOS build injects
 * this file after `app.js`; `app.js` calls in through `mac(name, ...)` and shares its state
 * and helpers through `window.__frameApp`. */
(function () {
  "use strict";

  if (document.documentElement.dataset.platform !== "macos") return;
  const {
    state, t, post, showToast, switchView, renderAll, renderAppRules, renderSettingsTab,
    renderWorkshopInspector, renderWorkshopGuideBanner, collectSettingsPayload,
  } = window.__frameApp;
  state.runningApps = [];

  // The paste shortcut as a Mac shows it.
  const pasteLabel = document.querySelector('#btn-paste-image [data-i18n="header.pasteImage"]');
  if (pasteLabel) {
    pasteLabel.dataset.i18n = "mac.header.pasteImage";
    pasteLabel.textContent = t("mac.header.pasteImage", "Paste Image (\u2318V)");
  }

  // macOS: an instant switch could not be applied or saved. Only that switch goes back, so other
  // settings not yet saved with "Save & Apply" are kept.
  window.__frameToggleFailed = function (setting, value, message) {
    const id = setting === "globalHotkeys" ? "set-global-hotkeys" : "set-close-tray";
    const el = document.getElementById(id);
    if (el) el.checked = Boolean(value);
    if (state.settings) {
      state.settings[setting === "globalHotkeys" ? "globalHotkeysEnabled" : setting] = Boolean(value);
    }
    if (message) showToast("error", message);
  };

  window.__frameReceiveSteam = function (steam) {
    const prev = state.steam;
    state.steam = steam;
    if (steam.lastItem && (!prev || prev.lastItem !== steam.lastItem)) state.steamBarDismissed = false;
    renderSteamBar();
    renderSteamSettings();
    renderSteamQr();
    renderWorkshopGuideBanner();
    if (state.discoverSource === "workshop") renderWorkshopInspector();
  };

  function steamReady() {
    const s = state.steam;
    return Boolean(s && s.user && s.owned !== false);
  }

  function steamJobText(s) {
    if (!s || !s.job) return "";
    if (s.job === "signIn") return t("steam.job.signIn", "Waiting for Steam sign-in…");
    if (s.installing) return t("steam.bar.installing", "Preparing the Steam downloader (first use only)…");
    if (s.job === "weFiles") return t("steam.job.weFiles", "Downloading scene files…");
    return t("steam.job.item", "Downloading Workshop item {id}…", { id: s.job.slice("workshop:".length) });
  }

  // Fills a `.ws-dl-fill` bar and its percent label; no progress yet shows a moving bar.
  function paintSteamProgress(fill, pctEl, s) {
    const pct = s && typeof s.progress === "number" ? s.progress : 0;
    fill.classList.toggle("is-indeterminate", pct <= 0);
    fill.style.width = `${pct}%`;
    pctEl.textContent = pct > 0 ? `${Math.floor(pct)}%` : "";
  }

  // Draws the QR code DepotDownloader prints as text: one line per module row and "██" (two
  // characters) per dark module, spaces for light ones.
  function drawSteamQr(lines) {
    const canvas = document.getElementById("steam-qr-canvas");
    const ctx = canvas.getContext("2d");
    ctx.fillStyle = "#fff";
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    if (!lines.length) return;
    const cols = Math.ceil(Math.max(...lines.map((l) => [...l].length)) / 2);
    const rows = lines.length;
    const cell = Math.max(1, Math.floor(Math.min(canvas.width / cols, canvas.height / rows)));
    const ox = Math.floor((canvas.width - cols * cell) / 2);
    const oy = Math.floor((canvas.height - rows * cell) / 2);
    ctx.fillStyle = "#000";
    lines.forEach((line, r) => {
      const chars = [...line];
      for (let c = 0; c < cols; c += 1) {
        if (chars[c * 2] === "█") ctx.fillRect(ox + c * cell, oy + r * cell, cell, cell);
      }
    });
  }

  function renderSteamQr() {
    const modal = document.getElementById("steam-qr-modal");
    if (!modal) return;
    const s = state.steam;
    const signingIn = Boolean(s && s.job === "signIn");
    modal.hidden = !signingIn;
    if (!signingIn) return;
    const qr = s.qr || [];
    document.getElementById("steam-qr-canvas").hidden = qr.length === 0;
    const wait = document.getElementById("steam-qr-wait");
    wait.hidden = qr.length > 0;
    wait.textContent = s.installing
      ? t("steam.qrInstalling", "Downloading the Steam downloader (32 MB, first use only)…")
      : t("steam.qrWait", "Connecting to Steam…");
    drawSteamQr(qr);
  }

  function steamItemTitle(id) {
    const ws = state.workshop.items.find((i) => i.id === id);
    const local = state.library.find((w) => w.id === id);
    return (local && local.title) || (ws && ws.title) || id;
  }

  function renderSteamBar() {
    const bar = document.getElementById("steam-job-bar");
    if (!bar) return;
    const s = state.steam;
    const running = Boolean(s && s.job && s.job !== "signIn");
    const done = Boolean(!running && s && s.lastItem && !state.steamBarDismissed);
    bar.hidden = !running && !done;
    if (bar.hidden) return;
    const text = document.getElementById("steam-bar-text");
    const fill = document.getElementById("steam-bar-fill");
    const pctEl = document.getElementById("steam-bar-pct");
    document.getElementById("steam-bar-track").hidden = !running;
    document.getElementById("steam-bar-cancel").hidden = !running;
    document.getElementById("steam-bar-show").hidden = running;
    document.getElementById("steam-bar-close").hidden = running;
    if (running) {
      const id = s.job.startsWith("workshop:") ? s.job.slice("workshop:".length) : null;
      text.textContent = id && !s.installing
        ? t("steam.bar.item", "Downloading {title}…", { title: steamItemTitle(id) })
        : steamJobText(s);
      paintSteamProgress(fill, pctEl, s);
    } else {
      text.textContent = t("steam.bar.done", "Downloaded {title}", { title: steamItemTitle(s.lastItem) });
      pctEl.textContent = "";
    }
  }

  function showSteamItem(id) {
    const local = state.library.find((w) => w.id === id);
    switchView("installed");
    if (local) {
      state.selectedKey = local.key;
      renderAll();
    }
  }

  function renderSteamSettings() {
    const card = document.getElementById("steam-card");
    if (!card) return;
    card.hidden = false;
    const s = state.steam;
    if (!s) return;
    const status = document.getElementById("steam-status");
    if (!s.user) {
      status.textContent = t("steam.status.signedOut", "Sign in with the Steam Mobile App to download Workshop wallpapers. Your account must own Wallpaper Engine.");
    } else if (s.owned === false) {
      status.textContent = t("steam.status.notOwned", "Signed in as {user}. This account does not own Wallpaper Engine; buy it on Steam to download Workshop wallpapers.", { user: s.user });
    } else {
      status.textContent = t("steam.status.ready", "Signed in as {user}.", { user: s.user });
    }
    const busy = Boolean(s.job);
    const signIn = document.getElementById("steam-signin");
    signIn.hidden = Boolean(s.user);
    signIn.disabled = busy;
    document.getElementById("steam-buy").hidden = s.owned !== false;
    document.getElementById("steam-signout").hidden = !s.user;
    document.getElementById("steam-we-row").hidden = !steamReady();
    const weBtn = document.getElementById("steam-we-download");
    weBtn.disabled = busy;
    weBtn.textContent = s.weFiles
      ? t("steam.weUpdate", "Update Scene Files")
      : t("steam.weDownload", "Download Scene Files");
    const jobRow = document.getElementById("steam-job-row");
    jobRow.hidden = !busy || s.job === "signIn";
    if (!jobRow.hidden) {
      document.getElementById("steam-job").textContent = steamJobText(s);
      paintSteamProgress(document.getElementById("steam-job-fill"), document.getElementById("steam-job-pct"), s);
    }
  }

  function renderMacWorkshopActions(item) {
    const subBtn = document.getElementById("ws-btn-subscribe");
    const dlBtn = document.getElementById("ws-btn-steam-downloads");
    const hint = document.getElementById("ws-insp-hint");
    const box = document.getElementById("ws-dl-progress");
    const s = state.steam;
    const running = Boolean(s && s.job === `workshop:${item.id}`);
    if (dlBtn) dlBtn.hidden = true;
    box.hidden = !running;
    if (item.installed) return;
    if (s && s.owned === false) {
      subBtn.disabled = false;
      subBtn.textContent = t("steam.buy", "Buy on Steam");
      hint.textContent = t("steam.hintNotOwned", "Workshop downloads need Wallpaper Engine on your Steam account.");
      return;
    }
    subBtn.disabled = running || Boolean(s && s.job);
    subBtn.textContent = running
      ? t("common.downloading", "Downloading…")
      : (s && s.user ? t("steam.download", "Download") : t("steam.signInDownload", "Sign in & Download"));
    if (running) {
      document.getElementById("ws-dl-stage").textContent = steamJobText(s);
      paintSteamProgress(document.getElementById("ws-dl-fill"), document.getElementById("ws-dl-pct"), s);
      document.getElementById("ws-dl-bytes").textContent = t("steam.viaSteam", "From Steam");
      hint.textContent = t("steam.hintRunning", "The item appears in Installed when the download ends.");
    } else if (!s || !s.user) {
      hint.textContent = t("steam.hintSignIn", "Sign in with the Steam Mobile App once; downloads then take one click.");
    } else if (item.wallpaperType === "Scene" && !s.weFiles) {
      hint.textContent = t("steam.hintScene", "Scene wallpapers also need the scene files: Settings > Library and System.");
    } else {
      hint.textContent = t("steam.hintDownload", "Downloads from Steam into your library.");
    }
  }

  // macOS: a sidebar with seven sections. The cards keep their IDs and are moved, so
  // `renderSettings` and every listener work as on Windows.
  const MAC_SETTINGS_SECTIONS = [
    ["general", "mac.settings.section.general", "General", [
      ["settings.group.language", "Language", ["#set-language"]],
      ["settings.group.windowStartup", "Window & Startup Behavior", ["#set-open-at-login", "#set-close-tray", "@wizard"]],
    ]],
    ["display", "mac.settings.section.display", "Display & Performance", [
      ["settings.group.display", "Display", ["#set-default-monitor", "#set-single-decode", "#set-smooth-transition", "#set-hide-icons", "#set-sync-desktop-picture"]],
      ["settings.group.graphics", "Graphics", ["#quality-presets", "#set-fps", "#set-render-scale", "#set-particle-density", "#set-parallax"]],
      ["@advanced", "", ["#set-bloom", "#set-shadow-quality", "#set-reflections", "#set-ssao"]],
    ]],
    ["pause", "mac.settings.section.pauseAudio", "Pause & Audio", [
      ["settings.group.pausePower", "Pause & Power", ["#set-pause-fs", "#set-pause-max", "#set-pause-focus", "#set-pause-all", "#set-pause-bat", "#set-pause-battery", "#set-pause-free-mem"]],
      ["settings.group.audio", "Audio", ["#set-volume", "#set-muted", "#set-mute-other-audio", "#set-mute-fs", "#set-mute-max", "#set-resume-audio", "#set-sound-reaction"]],
    ]],
    ["rules", "mac.settings.section.appRules", "App Rules", [
      [null, "", ["#app-rules-list"]],
    ]],
    ["shortcuts", "mac.settings.section.shortcuts", "Shortcuts", [
      [null, "", ["#set-global-hotkeys", ".hotkey-legend-card", "#shortcut-list"]],
    ]],
    ["library", "mac.settings.section.library", "Library", [
      [null, "", ["#steam-card", "#set-we-assets", "#dir-list", "#btn-we-import", "#set-steam-profile", "#set-hide-we-presets", "#hidden-wallpapers-card"]],
    ]],
    ["updates", "mac.settings.section.updates", "Updates & About", [
      ["settings.group.updates", "Updates & Diagnostics", ["#set-check-updates", "#set-include-prereleases", "#btn-open-logs", "@config"]],
    ]],
  ];

  // Line icons for the settings sections, drawn as the main tabs' icons (16-unit box, 1.45 stroke).
  const MAC_SETTINGS_ICONS = {
    general: '<path d="M2.5 4.5H3.9M7.1 4.5H13.5M2.5 8H8.9M12.1 8H13.5M2.5 11.5H4.9M8.1 11.5H13.5" stroke-linecap="round"/><circle cx="5.5" cy="4.5" r="1.6"/><circle cx="10.5" cy="8" r="1.6"/><circle cx="6.5" cy="11.5" r="1.6"/>',
    display: '<rect x="1.8" y="2.4" width="12.4" height="8.6" rx="1.4"/><path d="M6 13.6H10M8 11V13.6" stroke-linecap="round"/>',
    pause: '<path d="M2.4 6.2H4.8L8 3.4V12.6L4.8 9.8H2.4Z" stroke-linejoin="round"/><path d="M11 5.4V10.6M13.4 5.4V10.6" stroke-linecap="round"/>',
    rules: '<rect x="2" y="2" width="12" height="12" rx="2"/><path d="M4.8 6L6 7.2L8 5.2M4.8 10.2L6 11.4L8 9.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M9.8 6.2H11.4M9.8 10.4H11.4" stroke-linecap="round"/>',
    shortcuts: '<rect x="1.6" y="3.8" width="12.8" height="8.4" rx="1.6"/><path d="M4.2 6.6H4.3M6.7 6.6H6.8M9.2 6.6H9.3M11.7 6.6H11.8M5.4 9.6H10.6" stroke-linecap="round"/>',
    library: '<path d="M1.8 4.2C1.8 3.4 2.4 2.8 3.2 2.8H6L7.4 4.3H12.8C13.6 4.3 14.2 4.9 14.2 5.7V11.8C14.2 12.6 13.6 13.2 12.8 13.2H3.2C2.4 13.2 1.8 12.6 1.8 11.8Z" stroke-linejoin="round"/>',
    updates: '<path d="M13.2 8A5.2 5.2 0 1 1 11.6 4.2" stroke-linecap="round"/><path d="M12 1.8V4.6H9.2" stroke-linecap="round" stroke-linejoin="round"/>',
  };

  function macTextEl(tag, className, key, fallback) {
    const el = document.createElement(tag);
    if (className) el.className = className;
    el.dataset.i18n = key;
    el.textContent = fallback;
    return el;
  }

  /** A settings row built on macOS for a control that lives in the page head on Windows. */
  function macSettingRow(key, fallback, control, desc) {
    const card = document.createElement("div");
    card.className = "win-setting-card";
    const lead = document.createElement("div");
    lead.className = "setting-lead";
    const text = document.createElement("div");
    text.appendChild(macTextEl("div", "setting-title", key, fallback));
    if (desc) {
      const d = document.createElement("div");
      d.className = "setting-desc";
      d.appendChild(desc);
      text.appendChild(d);
    }
    lead.appendChild(text);
    card.append(lead, control);
    return card;
  }

  function macSettingsCard(ref) {
    if (ref === "@wizard") {
      return macSettingRow("mac.settings.setupWizard", "Setup Wizard", document.getElementById("btn-run-wizard"));
    }
    if (ref === "@config") {
      return macSettingRow("mac.settings.configFile", "Settings file", document.getElementById("btn-open-config-dir"),
        document.getElementById("settings-config-path"));
    }
    const el = document.querySelector(ref);
    return el && (el.closest(".win-setting-card") || el);
  }

  /** `Ctrl+Alt+Shift+K` as a Mac shows it: ⌃⌥⇧K. The saved keys keep their shared names. */
  function macKeysLabel(keys) {
    return keys.replace("Ctrl+", "\u2303").replace("Alt+", "\u2325").replace("Shift+", "\u21E7");
  }

  /** The user's own shortcuts are drawn by `app.js`; their key buttons get Mac symbols. */
  function relabelShortcutKeys() {
    const list = document.getElementById("shortcut-list");
    if (!list) return;
    const relabel = () => {
      for (const button of list.querySelectorAll(".shortcut-keys")) {
        const text = button.textContent;
        if (!text.includes(" + ")) continue;
        const label = macKeysLabel(text.split(" + ").join("+"));
        if (label !== text) button.textContent = label;
      }
    };
    new MutationObserver(relabel).observe(list, { childList: true, subtree: true, characterData: true });
    relabel();
  }

  function setupMacSettingsLayout() {
    const subnav = document.getElementById("settings-subnav");
    if (!subnav) return;
    relabelShortcutKeys();
    const layout = document.createElement("div");
    layout.className = "mac-settings";
    const nav = document.createElement("nav");
    nav.className = "mac-settings-nav";
    nav.id = "mac-settings-nav";
    nav.setAttribute("role", "tablist");
    nav.setAttribute("aria-orientation", "vertical");
    nav.dataset.i18nAriaLabel = "settings.categoriesAria";
    nav.setAttribute("aria-label", "Settings Categories");
    const panes = document.createElement("div");
    panes.className = "mac-settings-panes";
    for (const [id, key, fallback, groups] of MAC_SETTINGS_SECTIONS) {
      // The label is its own element: the translation pass replaces the text of `data-i18n` nodes.
      const tab = document.createElement("button");
      tab.className = "mac-settings-tab";
      const icon = document.createElementNS("http://www.w3.org/2000/svg", "svg");
      icon.setAttribute("class", "mac-settings-tab-ico");
      icon.setAttribute("viewBox", "0 0 16 16");
      icon.setAttribute("fill", "none");
      icon.setAttribute("stroke", "currentColor");
      icon.setAttribute("stroke-width", "1.45");
      icon.setAttribute("aria-hidden", "true");
      icon.innerHTML = MAC_SETTINGS_ICONS[id] || "";
      tab.append(icon, macTextEl("span", "mac-settings-tab-label", key, fallback));
      tab.type = "button";
      tab.id = `mac-settings-tab-${id}`;
      tab.dataset.macSection = id;
      tab.setAttribute("role", "tab");
      tab.setAttribute("aria-controls", `mac-settings-pane-${id}`);
      nav.appendChild(tab);

      const pane = document.createElement("section");
      pane.className = "mac-settings-pane";
      pane.id = `mac-settings-pane-${id}`;
      pane.dataset.macPane = id;
      pane.setAttribute("role", "tabpanel");
      pane.setAttribute("aria-labelledby", tab.id);
      pane.appendChild(macTextEl("h2", "mac-settings-title", key, fallback));
      for (const [labelKey, labelText, refs] of groups) {
        const stack = document.createElement("div");
        stack.className = "settings-stack";
        for (const ref of refs) {
          const card = macSettingsCard(ref);
          if (card) stack.appendChild(card);
        }
        if (labelKey === "@advanced") {
          const details = document.createElement("details");
          details.className = "mac-settings-advanced";
          details.appendChild(macTextEl("summary", "settings-group-label", "mac.settings.advanced", "Advanced"));
          details.appendChild(stack);
          pane.appendChild(details);
          continue;
        }
        if (labelKey) pane.appendChild(macTextEl("div", "settings-group-label", labelKey, labelText));
        pane.appendChild(stack);
      }
      panes.appendChild(pane);
    }
    layout.append(nav, panes);
    subnav.after(layout);

    nav.addEventListener("click", (e) => {
      const tab = e.target.closest("[data-mac-section]");
      if (!tab) return;
      state.settingsTab = tab.dataset.macSection;
      renderSettingsTab();
    });
    nav.addEventListener("keydown", (e) => {
      const keys = { ArrowDown: 1, ArrowUp: -1, Home: -Infinity, End: Infinity };
      if (!(e.key in keys)) return;
      e.preventDefault();
      const ids = MAC_SETTINGS_SECTIONS.map(([id]) => id);
      const at = ids.indexOf(state.settingsTab);
      const step = keys[e.key];
      const next = Number.isFinite(step)
        ? (at + step + ids.length) % ids.length
        : (step < 0 ? 0 : ids.length - 1);
      state.settingsTab = ids[next];
      renderSettingsTab();
      document.getElementById(`mac-settings-tab-${ids[next]}`).focus();
    });
    state.settingsTab = "general";
  }

  // macOS: rules name bundle IDs, picked from the running apps or typed in.
  function setupMacAppPicker(input) {
    // The placeholder is set in `renderMacAppPicker`, so the Windows one is not restored.
    delete input.dataset.i18nPlaceholder;
    const row = document.createElement("div");
    row.className = "rule-add-row";
    row.id = "app-rule-picker";
    const sel = document.createElement("select");
    sel.id = "app-rule-running";
    sel.className = "win-select";
    sel.addEventListener("change", () => {
      if (sel.value) input.value = sel.value;
      input.focus();
    });
    const refresh = document.createElement("button");
    refresh.type = "button";
    refresh.id = "btn-refresh-running-apps";
    refresh.className = "win-btn";
    refresh.addEventListener("click", () => post({ cmd: "listRunningApps" }));
    row.append(sel, refresh);
    const addRow = input.closest(".rule-add-row");
    addRow.parentNode.insertBefore(row, addRow);
    renderMacAppPicker();
    post({ cmd: "listRunningApps" });
  }

  function renderMacAppPicker() {
    const sel = document.getElementById("app-rule-running");
    if (!sel) return;
    const label = t("mac.appRules.pick", "Choose a running app");
    sel.setAttribute("aria-label", label);
    const refresh = document.getElementById("btn-refresh-running-apps");
    if (refresh) refresh.textContent = t("mac.appRules.refresh", "Refresh");
    const input = document.getElementById("app-rule-exe");
    if (input) input.placeholder = t("mac.appRules.placeholder", "Bundle ID, e.g. com.apple.Safari");
    const apps = state.runningApps || [];
    const prev = sel.value;
    sel.innerHTML = "";
    const first = document.createElement("option");
    first.value = "";
    first.textContent = label;
    sel.appendChild(first);
    apps.forEach((app) => {
      const opt = document.createElement("option");
      opt.value = app.bundleId;
      opt.textContent = `${app.name} (${app.bundleId})`;
      sel.appendChild(opt);
    });
    sel.value = apps.some((app) => app.bundleId === prev) ? prev : "";
  }

  function runningAppName(bundleId) {
    const id = String(bundleId || "").toLowerCase();
    const app = (state.runningApps || []).find((a) => String(a.bundleId).toLowerCase() === id);
    return app ? app.name : "";
  }

  // WebKit, as Safari, gives no focus to a clicked switch, slider or button, and its mouse-down
  // moves focus to the page. The Widgets panel is drawn anew, back at its top, when an update
  // comes while nothing in it has focus, so each change sent the panel back to the top. The
  // control that was used gets focus after that, as WebView2 gives it on Windows.
  const keepFocus = (e) => {
    const target = e.target instanceof Element ? e.target : null;
    const hit = target && target.closest("#wd-panel input, #wd-panel button, #wd-panel select, #wd-panel label");
    const control = hit && hit.tagName === "LABEL" ? hit.control : hit;
    if (control && document.activeElement !== control) control.focus({ preventScroll: true });
  };
  for (const type of ["click", "input", "change"]) document.addEventListener(type, keepFocus, true);

  // WebKit on macOS offers spelling corrections in text fields, and the first click after one
  // is offered only takes the offer away: a layout's Save needed two clicks. Names, cities and
  // colours need no correcting, so the Widgets panel's one-line fields have none.
  document.addEventListener("focusin", (e) => {
    const field = e.target instanceof Element ? e.target.closest('#wd-panel input[type="text"], #wd-panel input[type="search"]') : null;
    if (!field) return;
    field.spellcheck = false;
    for (const [name, value] of [["autocorrect", "off"], ["autocapitalize", "off"], ["autocomplete", "off"]]) {
      field.setAttribute(name, value);
    }
  }, true);

  window.__frameReceiveRunningApps = function (apps) {
    state.runningApps = Array.isArray(apps) ? apps : [];
    renderAppRules();
  };

  // macOS applies each change at once. These have their own commands and are left out.
  const MAC_OWN_COMMAND_FIELDS = ["open_at_login", "close_to_tray", "global_hotkeys_enabled", "language"];
  const MAC_OWN_COMMAND_IDS = ["set-open-at-login", "set-close-tray", "set-global-hotkeys", "set-language"];
  let macAutoSaveTimer = 0;

  function scheduleMacAutoSave(delayMs = 150) {
    if (!state.settings) return;
    clearTimeout(macAutoSaveTimer);
    macAutoSaveTimer = setTimeout(() => {
      const payload = collectSettingsPayload();
      for (const field of MAC_OWN_COMMAND_FIELDS) delete payload[field];
      // As with Save & Apply: the form shows what the backend keeps after sanitizing.
      state.shownSettings = {};
      post({ cmd: "saveSettings", ...payload, auto: true });
    }, delayMs);
  }

  function wireMacAutoSave() {
    const view = document.getElementById("view-settings");
    view.addEventListener("change", (e) => {
      const id = e.target && e.target.id;
      if (!id || !id.startsWith("set-") || MAC_OWN_COMMAND_IDS.includes(id)) return;
      scheduleMacAutoSave(id === "set-volume" ? 300 : 150);
    });
    // The slider saves once it rests, not on every step.
    view.addEventListener("input", (e) => {
      if (e.target && e.target.id === "set-volume") scheduleMacAutoSave(300);
    });
    view.addEventListener("click", (e) => {
      if (e.target.closest("#quality-presets .win-seg, #fps-presets .win-seg, #set-render-scale .win-seg, #set-particle-density .win-seg")) {
        scheduleMacAutoSave();
      }
    });
  }

  // Update dialog wording for the disk image (keys under `mac.update.`).
  const UPDATE_TEXT = {
    "stage.downloading": "Downloading the disk image…",
    "stage.verifying": "Verifying the disk image…",
    "stage.opened": "Opened in Finder",
    opened: "Disk Image Opened",
    dragToApplications: "Quit Frame Rust, then drag it into Applications",
    downloadOpen: "Download & Open",
  };

  // desktophut.com link-out (owner, 2026-12-26): its terms forbid listing and in-app downloads.
  const DESKTOPHUT_URL = "https://www.desktophut.com/";

  // Called by `app.js` through `mac(name, ...)`.
  window.__frameMac = {
    updateText: (key) => t(`mac.update.${key}`, UPDATE_TEXT[key]),
    workshopEmptyHint: () => t("mac.workshop.emptyHint", "Select any wallpaper to see its details and download it from Steam."),
    renderWorkshopGuide(text) {
      text.textContent = t(
        "steam.guide",
        "Sign in with the Steam Mobile App once, then use Download here or paste a Workshop ID or link above. Your Steam account must own Wallpaper Engine."
      );
      return true;
    },
    showWorkshopIdInput(isWs) {
      document.getElementById("ws-id-wrap").hidden = !isWs;
      document.getElementById("ws-id-download").hidden = !isWs;
    },
    renderWorkshopActions: renderMacWorkshopActions,
    workshopPrimaryAction(item) {
      if (state.steam && state.steam.owned === false) {
        post({ cmd: "openExternalUrl", url: state.steam.storeUrl });
      } else {
        post({ cmd: "workshopDownload", id_or_link: item.id });
      }
      return true;
    },
    setupSettingsLayout: setupMacSettingsLayout,
    renderSettingsTab() {
      if (!document.getElementById("mac-settings-nav")) return false;
      const ids = MAC_SETTINGS_SECTIONS.map(([id]) => id);
      if (!ids.includes(state.settingsTab)) state.settingsTab = "general";
      document.querySelectorAll("#mac-settings-nav [data-mac-section]").forEach((tab) => {
        const active = tab.dataset.macSection === state.settingsTab;
        tab.classList.toggle("is-active", active);
        tab.setAttribute("aria-selected", active ? "true" : "false");
        tab.tabIndex = active ? 0 : -1;
      });
      document.querySelectorAll(".mac-settings-pane").forEach((pane) => {
        pane.hidden = pane.dataset.macPane !== state.settingsTab;
      });
      return true;
    },
    renderAppPicker: renderMacAppPicker,
    decorateRule(main, rule) {
      const appName = runningAppName(rule.exe_name);
      if (appName) {
        const name = document.createElement("span");
        name.className = "rule-app-name";
        name.textContent = appName;
        main.appendChild(name);
      }
    },
    normalizeRuleExe(exe) {
      const picker = document.getElementById("app-rule-running");
      if (picker) picker.value = "";
      // A bundle ID, stored lowercased like `normalize_exe_name` does.
      return exe.toLowerCase();
    },
    scheduleAutoSave: () => scheduleMacAutoSave(),
    settingsOpened() {
      post({ cmd: "listRunningApps" });
    },
    setupAppPicker: setupMacAppPicker,
    wireAutoSave: wireMacAutoSave,
    wireWorkshop() {
      const idInput = document.getElementById("ws-id-input");
      const downloadById = () => {
        const value = idInput.value.trim();
        if (value) post({ cmd: "workshopDownload", id_or_link: value });
      };
      document.getElementById("ws-id-download").addEventListener("click", downloadById);
      idInput.addEventListener("keydown", (e) => {
        if (e.key === "Enter") downloadById();
      });
      document.getElementById("steam-signin").addEventListener("click", () => post({ cmd: "steamSignIn" }));
      document.getElementById("steam-signout").addEventListener("click", () => post({ cmd: "steamSignOut" }));
      document.getElementById("steam-buy").addEventListener("click", () => {
        if (state.steam) post({ cmd: "openExternalUrl", url: state.steam.storeUrl });
      });
      document.getElementById("mac-desktophut-open").addEventListener("click", () => {
        post({ cmd: "openExternalUrl", url: DESKTOPHUT_URL });
      });
      document.getElementById("steam-we-download").addEventListener("click", () => post({ cmd: "weFilesDownload" }));
      document.getElementById("steam-cancel").addEventListener("click", () => post({ cmd: "steamCancel" }));
      document.getElementById("steam-qr-close").addEventListener("click", () => post({ cmd: "steamCancel" }));
      document.getElementById("steam-bar-cancel").addEventListener("click", () => post({ cmd: "steamCancel" }));
      document.getElementById("steam-bar-show").addEventListener("click", () => {
        if (state.steam && state.steam.lastItem) showSteamItem(state.steam.lastItem);
        state.steamBarDismissed = true;
        renderSteamBar();
      });
      document.getElementById("steam-bar-close").addEventListener("click", () => {
        state.steamBarDismissed = true;
        renderSteamBar();
      });
      const onWorkshop = state.discoverSource === "workshop";
      document.getElementById("ws-id-wrap").hidden = !onWorkshop;
      document.getElementById("ws-id-download").hidden = !onWorkshop;
      renderSteamSettings();
      post({ cmd: "steamStatus" });
    },
    wireToggles() {
      // macOS saves these switches with their own commands; the auto-save leaves them out.
      [
        ["set-close-tray", "closeToTray"],
        ["set-global-hotkeys", "globalHotkeys"],
      ].forEach(([id, setting]) => {
        const el = document.getElementById(id);
        if (!el) return;
        el.addEventListener("change", () => {
          const value = Boolean(el.checked);
          if (state.settings) {
            state.settings[setting === "globalHotkeys" ? "globalHotkeysEnabled" : setting] = value;
          }
          post({ cmd: "setToggle", setting, value });
        });
      });
    },
  };
})();
