/* ==========================================================================
   Otto Showcase — Scroll-Driven Gear Rotation, Chapter Fades & Live Simulator
   ========================================================================== */
(() => {
  const prefersReducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");

  /* ------------------------------------------------------------------------
     1. Theme Toggle (mirrors Otto's Dark / Light workspace)
     ------------------------------------------------------------------------ */
  const htmlEl = document.documentElement;
  const themeBtn = document.getElementById("theme-toggle");
  const themeBtnText = themeBtn?.querySelector(".theme-toggle-text");
  const heroShot = document.getElementById("hero-screenshot");
  const inspectorImg = document.getElementById("inspector-img");
  const shotButtons = document.querySelectorAll("[data-shot]");

  function applyTheme(theme) {
    htmlEl.setAttribute("data-theme", theme);
    const isLight = theme === "light";
    if (themeBtn) {
      themeBtn.setAttribute("aria-pressed", String(isLight));
      themeBtn.setAttribute("aria-label", isLight ? "Switch to dark theme" : "Switch to light theme");
    }
    if (themeBtnText) {
      themeBtnText.textContent = isLight ? "Dark" : "Light";
    }
    if (heroShot) {
      heroShot.src = isLight ? "./assets/otto-light-hero.png" : "./assets/otto-dark-hero.png";
      heroShot.alt = isLight
        ? "Otto v0.5.0 running on Windows in light mode showing profiles, contextual mode strip, actions, inline editor, and activity log"
        : "Otto v0.5.0 running on Windows in dark mode showing profiles, contextual mode strip, actions, inline editor, and activity log";
    }
    setInspectorShot(theme);
  }

  function setInspectorShot(mode) {
    if (inspectorImg) {
      inspectorImg.src = mode === "light" ? "./assets/otto-light-hero.png" : "./assets/otto-dark-hero.png";
    }
    shotButtons.forEach((btn) => {
      const active = btn.getAttribute("data-shot") === mode;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-pressed", String(active));
    });
  }

  themeBtn?.addEventListener("click", () => {
    const next = htmlEl.getAttribute("data-theme") === "dark" ? "light" : "dark";
    applyTheme(next);
  });

  shotButtons.forEach((btn) => {
    btn.addEventListener("click", () => {
      const mode = btn.getAttribute("data-shot");
      if (mode) setInspectorShot(mode);
    });
  });

  /* ------------------------------------------------------------------------
     2. Clockwise Scroll-Driven Gear & Chapter Fade In/Out
     ------------------------------------------------------------------------ */
  const gearRotor = document.getElementById("gear-rotor");
  const gearAngleLabel = document.getElementById("gear-angle-label");
  const gearChapterLabel = document.getElementById("gear-chapter-label");
  const chapters = Array.from(document.querySelectorAll(".chapter"));
  const navLinks = Array.from(document.querySelectorAll('.site-header .menu a[href^="#"]'));

  let currentAngle = 0;
  let targetAngle = 0;
  let rafId = null;

  function computeScrollState() {
    const doc = document.documentElement;
    const maxScroll = Math.max(1, doc.scrollHeight - window.innerHeight);
    const scrollY = window.scrollY || window.pageYOffset;
    const progress = Math.min(1, Math.max(0, scrollY / maxScroll));

    // Rotate clockwise 0deg -> 270deg across the full document height
    targetAngle = progress * 270;

    // Fade chapters smoothly in and out as they enter/leave the focal band
    const viewportH = window.innerHeight;
    const focalY = viewportH * 0.46;
    let activeChapter = chapters[0];
    let bestDistance = Infinity;

    chapters.forEach((section, index) => {
      const rect = section.getBoundingClientRect();
      const center = rect.top + Math.min(rect.height * 0.45, viewportH * 0.45);
      const distance = Math.abs(center - focalY);

      if (distance < bestDistance) {
        bestDistance = distance;
        activeChapter = section;
      }

      if (prefersReducedMotion.matches) {
        section.style.setProperty("--chapter-opacity", "1");
        section.style.setProperty("--chapter-shift", "0px");
        return;
      }

      // Hero is always crisp at top; Download is always crisp at bottom
      if (index === 0 && scrollY < viewportH * 0.25) {
        section.style.setProperty("--chapter-opacity", "1");
        section.style.setProperty("--chapter-shift", "0px");
        return;
      }
      if (index === chapters.length - 1 && progress > 0.88) {
        section.style.setProperty("--chapter-opacity", "1");
        section.style.setProperty("--chapter-shift", "0px");
        return;
      }

      // Compute overlap ratio with the visible viewport
      const visibleTop = Math.max(rect.top, 0);
      const visibleBottom = Math.min(rect.bottom, viewportH);
      const visiblePx = Math.max(0, visibleBottom - visibleTop);
      const visibility = Math.min(1, visiblePx / Math.min(rect.height, viewportH * 0.62));

      // Gentle mechanical fade-in / fade-out (0.28..1.0) so content breathes with gear turns
      const opacity = 0.28 + 0.72 * Math.pow(visibility, 0.75);
      const shift = rect.top > focalY ? (1 - visibility) * 18 : -(1 - visibility) * 10;

      section.style.setProperty("--chapter-opacity", opacity.toFixed(3));
      section.style.setProperty("--chapter-shift", `${shift.toFixed(1)}px`);
    });

    if (activeChapter && gearChapterLabel) {
      gearChapterLabel.textContent = activeChapter.getAttribute("data-chapter") || "Overview";
    }

    if (activeChapter) {
      const id = activeChapter.id;
      navLinks.forEach((link) => {
        if (link.getAttribute("href") === `#${id}`) {
          link.setAttribute("aria-current", "location");
        } else {
          link.removeAttribute("aria-current");
        }
      });
    }
  }

  function animateGear() {
    if (prefersReducedMotion.matches) {
      rafId = null;
      return;
    }
    const diff = targetAngle - currentAngle;
    if (Math.abs(diff) > 0.05) {
      currentAngle += diff * 0.14;
      if (gearRotor) {
        gearRotor.style.setProperty("--gear-angle", `${currentAngle.toFixed(2)}deg`);
      }
      if (gearAngleLabel) {
        gearAngleLabel.textContent = `${Math.round(currentAngle)}°`;
      }
      rafId = requestAnimationFrame(animateGear);
    } else {
      currentAngle = targetAngle;
      if (gearRotor) {
        gearRotor.style.setProperty("--gear-angle", `${currentAngle.toFixed(2)}deg`);
      }
      if (gearAngleLabel) {
        gearAngleLabel.textContent = `${Math.round(currentAngle)}°`;
      }
      rafId = null;
    }
  }

  function onScrollOrResize() {
    computeScrollState();
    if (!rafId && !prefersReducedMotion.matches) {
      rafId = requestAnimationFrame(animateGear);
    }
  }

  window.addEventListener("scroll", onScrollOrResize, { passive: true });
  window.addEventListener("resize", onScrollOrResize, { passive: true });
  prefersReducedMotion.addEventListener("change", onScrollOrResize);
  onScrollOrResize();

  /* ------------------------------------------------------------------------
     3. Interface Inspector Hotspots
     ------------------------------------------------------------------------ */
  const regionCopy = {
    profiles: {
      title: "Profiles, hotkeys & tray switching",
      copy: "Organize separate automation sets with per-profile Target App rules, optional profile-specific global hotkeys, drag-and-drop reordering, and quick switching from the system tray submenu. Saved atomically with 3-copy rolling .bak backups."
    },
    actions: {
      title: "Action list, Mode Strip & inline editor",
      copy: "Filter all 121 keys in the searchable picker, choose Tap / Down / Up modes or interpolated Mouse Drag, attach On start / On completion / After elapsed or Before/After triggers, and use custom Dark/Light right-click context menus."
    },
    guards: {
      title: "Smart guards, window-close stop & hotkeys",
      copy: "Scope each profile to a Target App with optional stop-on-window-close (EnumWindows) or Pixel Color condition—zero global hooks. Control runs via F8 / F9 or per-profile RegisterHotKey bindings, plus opt-in keep-awake and floating running pill."
    },
    log: {
      title: "Cascadia Mono bounded FIFO activity log",
      copy: "Inspect lifecycle transitions, dispatches, skipped ticks, window-close stops, and validation warnings in real time. Typed Unicode text is never written to the log."
    }
  };

  const hotspotTabs = document.querySelectorAll(".hotspot-tab");
  const highlightBox = document.getElementById("inspector-highlight");
  const inspectorTitle = document.getElementById("inspector-title");
  const inspectorCopy = document.getElementById("inspector-copy");

  hotspotTabs.forEach((tab) => {
    tab.addEventListener("click", () => {
      const region = tab.getAttribute("data-region");
      if (!region || !regionCopy[region]) return;
      hotspotTabs.forEach((t) => {
        const active = t === tab;
        t.classList.toggle("is-active", active);
        t.setAttribute("aria-selected", String(active));
      });
      if (highlightBox) highlightBox.setAttribute("data-region", region);
      if (inspectorTitle) inspectorTitle.textContent = regionCopy[region].title;
      if (inspectorCopy) inspectorCopy.textContent = regionCopy[region].copy;
    });
  });

  /* ------------------------------------------------------------------------
     4. Core Functions Tabs
     ------------------------------------------------------------------------ */
  const specTabs = Array.from(document.querySelectorAll(".spec-tab"));
  specTabs.forEach((tab) => {
    tab.addEventListener("click", () => {
      const panelId = tab.getAttribute("aria-controls");
      specTabs.forEach((t) => {
        const active = t === tab;
        t.classList.toggle("is-active", active);
        t.setAttribute("aria-selected", String(active));
        const target = document.getElementById(t.getAttribute("aria-controls") || "");
        if (target) target.hidden = !active;
      });
      const panel = panelId ? document.getElementById(panelId) : null;
      if (panel) panel.hidden = false;
    });
  });

  /* ------------------------------------------------------------------------
     5. Interactive Otto Action & Deadline Simulator (Browser-only preview)
     ------------------------------------------------------------------------ */
  const presets = {
    space: { label: "Space", held: "Space", interval: 1800, hold: 250, releaseOrder: "Space" },
    chord: { label: "Ctrl+Shift+S", held: "Ctrl + Shift + S", interval: 2400, hold: 700, releaseOrder: "S → Shift → Ctrl" },
    click: { label: "Left Click (960, 540)", held: "Left Button", interval: 2000, hold: 200, releaseOrder: "Left Button (cursor restored)" },
    drag: { label: "Mouse Drag (200,300 → 720,540)", held: "Left Button (dragging)", interval: 2600, hold: 650, releaseOrder: "Left Button (mid-drag cleanup)" },
    chain: { label: "Space → Enter", held: "Space, then Enter", interval: 2200, hold: 300, releaseOrder: "Enter → Space" }
  };

  const presetEl = document.getElementById("sim-preset");
  const intervalEl = document.getElementById("sim-interval");
  const holdEl = document.getElementById("sim-hold");
  const guardAppEl = document.getElementById("sim-guard-app");
  const guardPixelEl = document.getElementById("sim-guard-pixel");
  const toggleBtn = document.getElementById("sim-toggle-btn");
  const stopBtn = document.getElementById("sim-stop-btn");
  const resetBtn = document.getElementById("sim-reset-btn");
  const phaseDot = document.getElementById("sim-phase-dot");
  const phaseText = document.getElementById("sim-phase-text");
  const heldText = document.getElementById("sim-held-text");
  const clockReadout = document.getElementById("sim-clock-readout");
  const playhead = document.getElementById("sim-playhead");
  const holdBar = document.getElementById("sim-track-hold");
  const logEl = document.getElementById("sim-log");
  const logCountEl = document.getElementById("sim-log-count");

  let simPhase = "idle"; // idle | running | paused
  let simStartTs = 0;
  let simElapsedMs = 0;
  let simTickCount = 0;
  let simDispatched = 0;
  let simIsHolding = false;
  let simRaf = null;
  let lastFrameTs = 0;

  function appendLog(line) {
    if (!logEl) return;
    const li = document.createElement("li");
    li.textContent = line;
    logEl.appendChild(li);
    while (logEl.children.length > 30) {
      logEl.removeChild(logEl.firstChild);
    }
    logEl.scrollTop = logEl.scrollHeight;
    if (logCountEl) {
      logCountEl.textContent = `${logEl.children.length} entries`;
    }
  }

  function getSimSettings() {
    const presetKey = presetEl?.value || "space";
    const preset = presets[presetKey] || presets.space;
    const interval = Math.min(10000, Math.max(400, Number(intervalEl?.value) || preset.interval));
    const hold = Math.min(interval - 100, Math.max(0, Number(holdEl?.value) || 0));
    return { preset, interval, hold };
  }

  function updateSimUI() {
    const { preset, interval, hold } = getSimSettings();
    if (phaseDot) phaseDot.setAttribute("data-phase", simPhase);
    if (phaseText) {
      phaseText.textContent = simPhase === "running" ? "Running" : simPhase === "paused" ? "Paused" : "Idle";
    }
    if (toggleBtn) {
      toggleBtn.textContent = simPhase === "running" ? "Pause (F8)" : simPhase === "paused" ? "Resume (F8)" : "Start (F8)";
    }
    if (stopBtn) {
      stopBtn.disabled = simPhase === "idle";
    }
    if (heldText) {
      heldText.textContent = simIsHolding ? `Held: ${preset.held}` : "Held: none";
    }
    if (clockReadout) {
      clockReadout.textContent = `Elapsed ${(simElapsedMs / 1000).toFixed(1)}s · Dispatched ${simDispatched}`;
    }
    if (holdBar) {
      const pct = Math.min(100, (hold / interval) * 100);
      holdBar.style.width = `${pct.toFixed(1)}%`;
    }
  }

  function stepSim(now) {
    if (simPhase !== "running") return;
    if (!lastFrameTs) lastFrameTs = now;
    const dt = now - lastFrameTs;
    lastFrameTs = now;
    simElapsedMs += dt;

    const { preset, interval, hold } = getSimSettings();
    const cyclePos = simElapsedMs % interval;
    const currentTick = Math.floor(simElapsedMs / interval);

    if (playhead) {
      playhead.style.left = `${((cyclePos / interval) * 100).toFixed(2)}%`;
    }

    if (currentTick > simTickCount) {
      simTickCount = currentTick;
      const appBlocked = guardAppEl?.checked;
      const pixelBlocked = guardPixelEl?.checked;

      if (appBlocked) {
        appendLog(`[GUARD] Skipped ${preset.label} — Target App not in focus.`);
        simIsHolding = false;
      } else if (pixelBlocked) {
        appendLog(`[GUARD] Skipped ${preset.label} — Pixel Color mismatch.`);
        simIsHolding = false;
      } else {
        simDispatched += 1;
        if (hold > 0) {
          simIsHolding = true;
          appendLog(`[INFO] Tick #${simDispatched}: Press ${preset.label} (hold ${hold} ms).`);
        } else {
          simIsHolding = false;
          appendLog(`[INFO] Tick #${simDispatched}: Dispatched ${preset.label}.`);
        }
      }
    }

    if (simIsHolding && cyclePos >= hold) {
      simIsHolding = false;
      appendLog(`[INFO] Released ${preset.releaseOrder}.`);
    }

    updateSimUI();
    simRaf = requestAnimationFrame(stepSim);
  }

  presetEl?.addEventListener("change", () => {
    const preset = presets[presetEl.value] || presets.space;
    if (intervalEl) intervalEl.value = String(preset.interval);
    if (holdEl) holdEl.value = String(preset.hold);
    appendLog(`[INFO] Selected preset: ${preset.label} (${preset.interval} ms interval, ${preset.hold} ms hold).`);
    updateSimUI();
  });

  toggleBtn?.addEventListener("click", () => {
    const { preset, interval, hold } = getSimSettings();
    if (simPhase === "idle") {
      simPhase = "running";
      simElapsedMs = 0;
      simTickCount = -1;
      simDispatched = 0;
      simIsHolding = false;
      lastFrameTs = 0;
      appendLog(`[INFO] Engine started: ${preset.label} every ${interval} ms (hold ${hold} ms).`);
      updateSimUI();
      simRaf = requestAnimationFrame(stepSim);
    } else if (simPhase === "running") {
      simPhase = "paused";
      if (simRaf) cancelAnimationFrame(simRaf);
      if (simIsHolding) {
        simIsHolding = false;
        appendLog(`[INFO] Paused — released held inputs (${preset.releaseOrder}).`);
      } else {
        appendLog("[INFO] Engine paused.");
      }
      updateSimUI();
    } else if (simPhase === "paused") {
      simPhase = "running";
      lastFrameTs = 0;
      appendLog("[INFO] Engine resumed.");
      updateSimUI();
      simRaf = requestAnimationFrame(stepSim);
    }
  });

  stopBtn?.addEventListener("click", () => {
    if (simPhase === "idle") return;
    const { preset } = getSimSettings();
    if (simRaf) cancelAnimationFrame(simRaf);
    const wasHolding = simIsHolding;
    simPhase = "idle";
    simIsHolding = false;
    if (wasHolding) {
      appendLog(`[STOP] Emergency Stop (F9): cancelled mid-hold, released ${preset.releaseOrder} in reverse order.`);
    } else {
      appendLog("[STOP] Emergency Stop (F9): engine returned to Idle.");
    }
    updateSimUI();
  });

  resetBtn?.addEventListener("click", () => {
    if (simRaf) cancelAnimationFrame(simRaf);
    simPhase = "idle";
    simElapsedMs = 0;
    simTickCount = 0;
    simDispatched = 0;
    simIsHolding = false;
    if (playhead) playhead.style.left = "0%";
    if (logEl) {
      logEl.innerHTML = "";
      appendLog("[INFO] Otto simulator reset (idle).");
    }
    updateSimUI();
  });

  intervalEl?.addEventListener("input", updateSimUI);
  holdEl?.addEventListener("input", updateSimUI);
  updateSimUI();

  /* ------------------------------------------------------------------------
     6. One-Click Copy Buttons (Commands & SHA-256 Checksums)
     ------------------------------------------------------------------------ */
  document.querySelectorAll(".copy-btn").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const text = btn.getAttribute("data-copy");
      if (!text) return;
      const original = btn.textContent;
      try {
        await navigator.clipboard.writeText(text);
        btn.textContent = "Copied";
      } catch {
        btn.textContent = "Select to copy";
      }
      setTimeout(() => {
        btn.textContent = original;
      }, 1500);
    });
  });
})();
