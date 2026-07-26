// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * barq — window logic.
 *
 * The controls build a `style` patch object rather than a whole style, so a
 * preset stays in force for everything the user has not touched. That patch,
 * plus the symbology and encoder options, is exactly the JSON body the HTTP
 * API takes — which is why the "Request" panel can show it verbatim and
 * promise the same bytes back.
 */

import * as backend from "./backend.js";

const $ = (id) => document.getElementById(id);
const els = new Proxy({}, { get: (_, id) => $(String(id)) });

const state = {
  caps: null,
  preset: null,
  rotation: "none",
  logo: null,          // base64, no data-url prefix
  ringColor: null,
  pupilColor: null,
  lastRequest: null,
  camera: null,        // MediaStream
  cameraLoop: 0,
  scanBusy: false,
};

/* ------------------------------------------------------------------ helpers */

let toastTimer;
function toast(message) {
  els.toast.textContent = message;
  els.toast.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    els.toast.hidden = true;
  }, 2600);
}

function debounce(fn, ms) {
  let t;
  return (...args) => {
    clearTimeout(t);
    t = setTimeout(() => fn(...args), ms);
  };
}

function hexToRgba(hex) {
  const h = hex.replace("#", "");
  return {
    r: parseInt(h.slice(0, 2), 16),
    g: parseInt(h.slice(2, 4), 16),
    b: parseInt(h.slice(4, 6), 16),
    a: 255,
  };
}

/** Accepts anything the core's colour parser does; falls back to opaque black. */
function colorToPaint(text) {
  const t = text.trim().toLowerCase();
  if (t === "transparent" || t === "none") {
    return { type: "solid", color: { r: 0, g: 0, b: 0, a: 0 } };
  }
  if (/^#[0-9a-f]{6}$/.test(t)) return { type: "solid", color: hexToRgba(t) };
  // Anything else (names, rgb(), #rgb) is handed to the backend as-is by
  // round-tripping through a temporary element, which normalises it to rgb().
  const probe = document.createElement("span");
  probe.style.color = t;
  if (!probe.style.color) return { type: "solid", color: hexToRgba("#000000") };
  document.body.append(probe);
  const computed = getComputedStyle(probe).color;
  probe.remove();
  const m = computed.match(/rgba?\(([^)]+)\)/);
  if (!m) return { type: "solid", color: hexToRgba("#000000") };
  const [r, g, b, a = "1"] = m[1].split(",").map((v) => v.trim());
  return {
    type: "solid",
    color: { r: +r, g: +g, b: +b, a: Math.round(parseFloat(a) * 255) },
  };
}

function currentSymbology() {
  return state.caps.symbologies.find((s) => s.slug === els.symbology.value);
}

/* ------------------------------------------------------------ request build */

function buildRequest() {
  const info = currentSymbology();
  const style = {};

  style.scale = Number(els.scale.value);
  const quiet = Number(els.quiet.value);
  if (quiet >= 0) style.quiet_zone = quiet;

  if (els["gradient-on"].checked) {
    style.foreground = {
      type: "linear",
      angle: Number(els["grad-angle"].value),
      stops: [
        { at: 0, color: hexToRgba(els["grad-a"].value) },
        { at: 1, color: hexToRgba(els["grad-b"].value) },
      ],
    };
  } else {
    style.foreground = colorToPaint(els.fg.value);
  }
  style.background = colorToPaint(els.bg.value);

  if (info.supports_module_styling) {
    style.module_shape = els.shape.value;
    style.module_gap = Number(els.gap.value);
    style.corner_radius = Number(els.radius.value);
    const finder = { shape: els["finder-shape"].value };
    if (state.ringColor) finder.ring = { type: "solid", color: hexToRgba(state.ringColor) };
    if (state.pupilColor) finder.center = { type: "solid", color: hexToRgba(state.pupilColor) };
    style.finder = finder;
  }

  if (info.kind === "linear") {
    style.bar_height = Number(els["bar-height"].value);
    style.hri = { show: els.hri.checked };
  }

  if (info.supports_logo && state.logo) {
    style.logo = {
      image_base64: state.logo,
      scale: Number(els["logo-scale"].value),
      excavate: els["logo-excavate"].checked,
    };
  }

  style.invert = els.invert.checked;
  style.rotation = state.rotation;

  if (els["frame-on"].checked || els.caption.value.trim()) {
    style.frame = { padding: els["frame-on"].checked ? 3 : 0 };
    const caption = els.caption.value.trim();
    if (caption) style.frame.caption = caption;
  }

  const options = {};
  const eccInput = $("ecc");
  if (eccInput && info.ecc.kind !== "fixed") options.ecc = String(eccInput.value);
  for (const el of document.querySelectorAll("#encoder-body [data-option]")) {
    const key = el.dataset.option;
    if (el.type === "checkbox") {
      if (el.checked) options[key] = true;
    } else if (el.value !== "" && el.value !== "auto") {
      options[key] = el.dataset.numeric ? Number(el.value) : el.value;
    }
  }

  const output = { format: els.format.value };
  const width = Number(els["raster-width"].value);
  if (width > 0) output.width = width;

  const request = {
    data: els.data.value,
    symbology: info.slug,
    output,
    style,
  };
  if (Object.keys(options).length) request.options = options;
  if (state.preset) request.preset = state.preset;
  return request;
}

/* ---------------------------------------------------------------- rendering */

const refresh = debounce(async () => {
  if (!state.caps) return;
  const request = buildRequest();
  els["request-json"].textContent = JSON.stringify(request, null, 2);

  if (!request.data) {
    setStage(null, "Type something to encode.");
    return;
  }

  els["stage-frame"].classList.add("is-stale");
  try {
    // The preview always renders as PNG: one format, no viewer quirks, and it
    // shows exactly what the rasterisers produce. The chosen export format is
    // rendered on demand instead, so a keystroke never builds a PDF.
    const res = await backend.encode({ ...request, output: { format: "png", width: 900 } });
    state.lastRequest = request;

    els.preview.src = res.data_url;
    els["stage-frame"].classList.remove("is-error");
    els["stage-caption"].classList.remove("is-error");
    showMetrics(res.metrics, res.encoded_text);
    showWarnings(res.warnings);
    els["stage-caption"].textContent =
      `${res.metrics.modules_wide}×${res.metrics.modules_high} modules · ` +
      `${Math.round(res.metrics.width)}×${Math.round(res.metrics.height)} units · ${res.encoded_text}`;
  } catch (e) {
    setStage(null, String(e.message ?? e), true);
    showWarnings([]);
  } finally {
    els["stage-frame"].classList.remove("is-stale");
  }
}, 90);

function setStage(src, caption, isError = false) {
  if (src) els.preview.src = src;
  else els.preview.removeAttribute("src");
  els["stage-caption"].textContent = caption;
  els["stage-caption"].classList.toggle("is-error", isError);
  els["stage-frame"].classList.toggle("is-error", isError);
  if (isError) state.lastRequest = null;
}

function showMetrics(m, encodedText) {
  const rows = [
    ["Modules", `${m.modules_wide} × ${m.modules_high}`],
    ["Module size", `${m.module_size}`],
    ["Quiet zone", `${m.quiet_zone}`],
    ["Canvas", `${Math.round(m.width)} × ${Math.round(m.height)}`],
    ["Density", `${(m.density * 100).toFixed(1)}%`],
    ["Encoded", encodedText.length > 22 ? encodedText.slice(0, 21) + "…" : encodedText],
  ];
  els.metrics.replaceChildren(
    ...rows.flatMap(([k, v]) => {
      const dt = document.createElement("dt");
      dt.textContent = k;
      const dd = document.createElement("dd");
      dd.textContent = v;
      return [dt, dd];
    }),
  );
}

function showWarnings(list) {
  if (!list.length) {
    const li = document.createElement("li");
    li.className = "is-clear";
    li.textContent = "No problems found. This should scan reliably.";
    els.warnings.replaceChildren(li);
    return;
  }
  els.warnings.replaceChildren(
    ...list.map((w) => {
      const li = document.createElement("li");
      li.className = w.severity === "warning" ? "is-warning" : "";
      li.textContent = w.message + " ";
      const code = document.createElement("code");
      code.textContent = w.code;
      li.append(code);
      return li;
    }),
  );
}

/* ------------------------------------------------------------ control setup */

function buildSymbologySelect() {
  els.symbology.replaceChildren(
    ...state.caps.symbologies.map((s) => {
      const o = document.createElement("option");
      o.value = s.slug;
      o.textContent = s.name;
      return o;
    }),
  );
  els["scan-formats"].replaceChildren(
    ...state.caps.symbologies.map((s) => {
      const o = document.createElement("option");
      o.value = s.slug;
      o.textContent = s.name;
      return o;
    }),
  );
}

function buildShapeSelects() {
  const fill = (el, values) =>
    el.replaceChildren(
      ...values.map((v) => {
        const o = document.createElement("option");
        o.value = v;
        o.textContent = v.replace(/_/g, " ").replace(/^./, (c) => c.toUpperCase());
        return o;
      }),
    );
  fill(els.shape, state.caps.module_shapes);
  fill(els["finder-shape"], state.caps.finder_shapes);
  els["finder-shape"].value = "match";
}

function buildFormatSelect() {
  els.format.replaceChildren(
    ...state.caps.output_formats.map((f) => {
      const o = document.createElement("option");
      o.value = f.slug;
      o.textContent = f.slug.toUpperCase() + (f.is_vector ? " · vector" : "");
      return o;
    }),
  );
  els.format.value = "svg";
}

function buildPresets() {
  els.presets.replaceChildren(
    ...[{ slug: null, label: "None" }, ...state.caps.presets].map((p) => {
      const b = document.createElement("button");
      b.type = "button";
      b.className = "chip" + (p.slug === state.preset ? " is-active" : "");
      b.textContent = p.label;
      b.dataset.preset = p.slug ?? "";
      b.addEventListener("click", () => {
        state.preset = p.slug;
        for (const chip of els.presets.children) chip.classList.remove("is-active");
        b.classList.add("is-active");
        if (p.style) adoptPresetStyle(p.style);
        refresh();
      });
      return b;
    }),
  );
}

/**
 * Move a preset's visible choices onto the controls.
 *
 * Without this the sliders would keep overriding the preset with their stale
 * values, and picking "Ocean" would produce something that is not Ocean.
 */
function adoptPresetStyle(style) {
  els.shape.value = style.module_shape;
  els.gap.value = style.module_gap;
  els.radius.value = style.corner_radius;
  els["finder-shape"].value = style.finder?.shape ?? "match";
  els.invert.checked = style.invert;

  const asHex = (c) =>
    "#" + [c.r, c.g, c.b].map((v) => v.toString(16).padStart(2, "0")).join("");

  if (style.foreground.type === "linear") {
    els["gradient-on"].checked = true;
    els["grad-a"].value = asHex(style.foreground.stops[0].color);
    els["grad-b"].value = asHex(style.foreground.stops.at(-1).color);
    els["grad-angle"].value = style.foreground.angle;
  } else {
    els["gradient-on"].checked = false;
    els.fg.value = asHex(style.foreground.color);
    els["fg-swatch"].value = asHex(style.foreground.color);
  }
  if (style.background.type === "solid") {
    els.bg.value = asHex(style.background.color);
    els["bg-swatch"].value = asHex(style.background.color);
  }

  state.ringColor = style.finder?.ring ? asHex(style.finder.ring.color ?? { r: 0, g: 0, b: 0 }) : null;
  state.pupilColor = style.finder?.center ? asHex(style.finder.center.color ?? { r: 0, g: 0, b: 0 }) : null;
  if (state.ringColor) els["ring-swatch"].value = state.ringColor;
  if (state.pupilColor) els["pupil-swatch"].value = state.pupilColor;

  if (style.quiet_zone != null) els.quiet.value = style.quiet_zone;
  syncOutputs();
  els["gradient-row"].hidden = !els["gradient-on"].checked;
}

/** Show only the controls the selected symbology can actually use. */
function applySymbologyConstraints() {
  const info = currentSymbology();
  els["input-rule"].textContent = info.input_rule;
  els["symbology-note"].textContent = info.description;

  const styleable = info.supports_module_styling;
  els["shape-field"].hidden = !styleable;
  els["shape-tuning"].hidden = !styleable;
  els["finder-group"].hidden = info.slug !== "qr";
  els["logo-group"].hidden = !info.supports_logo;

  els["linear-field"].hidden = info.kind !== "linear";
  els["hri-field"].hidden = !info.has_hri;

  buildEccControl(info);
  buildEncoderOptions(info);
}

function buildEccControl(info) {
  const holder = els["ecc-holder"];
  const note = els["ecc-note"];
  holder.replaceChildren();

  if (info.ecc.kind === "fixed") {
    els["ecc-field"].hidden = true;
    note.textContent = info.ecc.note;
    return;
  }
  els["ecc-field"].hidden = false;

  if (info.ecc.kind === "levels") {
    const select = document.createElement("select");
    select.id = "ecc";
    for (const [i, v] of info.ecc.values.entries()) {
      const o = document.createElement("option");
      o.value = v;
      o.textContent = `${v} — recovers about ${info.ecc.recovery_percent[i]}%`;
      select.append(o);
    }
    select.value = info.ecc.default;
    select.addEventListener("change", refresh);
    holder.append(select);
    note.textContent = "Higher correction survives more damage but needs a bigger symbol.";
  } else {
    const input = document.createElement("input");
    input.type = "number";
    input.id = "ecc";
    input.min = info.ecc.min;
    input.max = info.ecc.max;
    input.value = info.ecc.default;
    input.addEventListener("input", refresh);
    holder.append(input);
    note.textContent = info.ecc.note;
  }
}

/** Symbology-specific encoder knobs, declared once and rebuilt on change. */
const ENCODER_OPTIONS = {
  qr: [
    { key: "qr_version", label: "Version (1-40)", type: "number", min: 1, max: 40 },
    { key: "qr_mask", label: "Mask pattern (0-7)", type: "number", min: 0, max: 7 },
    { key: "gs1", label: "Encode as GS1", type: "checkbox" },
  ],
  data_matrix: [
    {
      key: "data_matrix_shape",
      label: "Symbol shape",
      type: "select",
      values: ["auto", "square", "rectangle"],
    },
    { key: "gs1", label: "Encode as GS1", type: "checkbox" },
  ],
  aztec: [
    { key: "aztec_layers", label: "Layers (-4..32, 0 = auto)", type: "number", min: -4, max: 32 },
  ],
  pdf417: [{ key: "pdf417_compact", label: "Compact mode", type: "checkbox" }],
  code128: [
    { key: "code128_set", label: "Code set", type: "select", values: ["auto", "a", "b", "c"] },
    { key: "gs1", label: "Encode as GS1 (GS1-128)", type: "checkbox" },
  ],
  telepen: [{ key: "telepen_numeric", label: "Numeric mode", type: "checkbox" }],
};

function buildEncoderOptions(info) {
  const specs = ENCODER_OPTIONS[info.slug] ?? [];
  const group = els["encoder-options"];
  group.hidden = specs.length === 0;
  const body = els["encoder-body"];
  body.replaceChildren();

  for (const spec of specs) {
    if (spec.type === "checkbox") {
      const label = document.createElement("label");
      label.className = "field__toggle";
      const input = document.createElement("input");
      input.type = "checkbox";
      input.dataset.option = spec.key;
      input.addEventListener("change", refresh);
      const span = document.createElement("span");
      span.textContent = spec.label;
      label.append(input, span);
      body.append(label);
      continue;
    }

    const label = document.createElement("label");
    label.className = "stack spaced";
    const caption = document.createElement("span");
    caption.className = "field__sub";
    caption.textContent = spec.label;
    label.append(caption);

    if (spec.type === "select") {
      const select = document.createElement("select");
      select.dataset.option = spec.key;
      for (const v of spec.values) {
        const o = document.createElement("option");
        o.value = v;
        o.textContent = v.replace(/^./, (c) => c.toUpperCase());
        select.append(o);
      }
      select.addEventListener("change", refresh);
      label.append(select);
    } else {
      const input = document.createElement("input");
      input.type = "number";
      input.dataset.option = spec.key;
      input.dataset.numeric = "1";
      if (spec.min !== undefined) input.min = spec.min;
      if (spec.max !== undefined) input.max = spec.max;
      input.placeholder = "auto";
      input.addEventListener("input", refresh);
      label.append(input);
    }
    body.append(label);
  }
}

function syncOutputs() {
  els["gap-out"].value = Number(els.gap.value).toFixed(2);
  els["radius-out"].value = Number(els.radius.value).toFixed(2);
  els["scale-out"].value = els.scale.value;
  els["bar-out"].value = els["bar-height"].value;
  els["logo-scale-out"].value = Number(els["logo-scale"].value).toFixed(2);
  const q = Number(els.quiet.value);
  els["quiet-out"].value = q < 0 ? "auto" : String(q);
}

/* --------------------------------------------------------------- create tab */

function wireCreate() {
  const live = ["input", "change"];
  const watch = (id) => {
    for (const ev of live) els[id]?.addEventListener(ev, () => {
      syncOutputs();
      refresh();
    });
  };
  [
    "data", "gap", "radius", "scale", "quiet", "bar-height", "logo-scale",
    "shape", "hri", "invert", "frame-on", "caption", "grad-angle",
    "gradient-on", "logo-excavate", "finder-shape", "format", "raster-width",
  ].forEach(watch);

  els.symbology.addEventListener("change", () => {
    applySymbologyConstraints();
    refresh();
  });

  // Keep the colour pickers and the text fields in step, in both directions.
  for (const [text, swatch] of [["fg", "fg-swatch"], ["bg", "bg-swatch"]]) {
    els[swatch].addEventListener("input", () => {
      els[text].value = els[swatch].value;
      refresh();
    });
    els[text].addEventListener("input", () => {
      if (/^#[0-9a-f]{6}$/i.test(els[text].value)) els[swatch].value = els[text].value;
      refresh();
    });
  }

  els["gradient-on"].addEventListener("change", () => {
    els["gradient-row"].hidden = !els["gradient-on"].checked;
  });
  for (const id of ["grad-a", "grad-b"]) els[id].addEventListener("input", refresh);

  els["ring-swatch"].addEventListener("input", () => {
    state.ringColor = els["ring-swatch"].value;
    refresh();
  });
  els["pupil-swatch"].addEventListener("input", () => {
    state.pupilColor = els["pupil-swatch"].value;
    refresh();
  });
  els["ring-clear"].addEventListener("click", () => {
    state.ringColor = null;
    refresh();
  });
  els["pupil-clear"].addEventListener("click", () => {
    state.pupilColor = null;
    refresh();
  });

  for (const chip of els.rotate.querySelectorAll("[data-rotate]")) {
    chip.addEventListener("click", () => {
      state.rotation = chip.dataset.rotate;
      for (const c of els.rotate.children) c.classList.remove("is-active");
      chip.classList.add("is-active");
      refresh();
    });
  }

  els["logo-pick"].addEventListener("click", async () => {
    const dataUrl = await backend.openImage();
    if (!dataUrl) return;
    state.logo = dataUrl.split("base64,").pop();
    els["logo-clear"].disabled = false;
    refresh();
  });
  els["logo-clear"].addEventListener("click", () => {
    state.logo = null;
    els["logo-clear"].disabled = true;
    refresh();
  });

  els.save.addEventListener("click", saveOutput);
  els["copy-image"].addEventListener("click", copyImage);
  els["copy-text"].addEventListener("click", copySource);
  els["copy-request"].addEventListener("click", async () => {
    await navigator.clipboard.writeText(els["request-json"].textContent);
    toast("Request copied");
  });
}

/** Render the currently chosen export format, which the preview skips. */
async function renderExport() {
  if (!state.lastRequest) return null;
  return backend.encode(state.lastRequest);
}

/** UTF-8 safe base64, for the text formats whose bytes we hold as a string. */
function base64OfText(text) {
  const bytes = new TextEncoder().encode(text);
  let binary = "";
  for (const b of bytes) binary += String.fromCharCode(b);
  return btoa(binary);
}

async function saveOutput() {
  try {
    const res = await renderExport();
    if (!res) return toast("Nothing to save yet");
    const format = state.caps.output_formats.find((f) => f.slug === res.format);
    const base64 = res.base64 ?? base64OfText(res.text);
    const saved = await backend.save(`barq-${res.symbology}.${format.extension}`, base64, res.mime);
    toast(saved ? `Saved ${saved}` : "Save cancelled");
  } catch (e) {
    toast(`Could not save: ${e.message ?? e}`);
  }
}

async function copyImage() {
  if (!state.lastRequest) return toast("Nothing to copy yet");
  try {
    // The clipboard only accepts a handful of image types; PNG is the one
    // every platform agrees on, so re-render as PNG rather than copying the
    // chosen export format and failing.
    const png = await backend.encode({ ...state.lastRequest, output: { format: "png", width: 1024 } });
    const blob = await (await fetch(png.data_url)).blob();
    await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
    toast("Image copied");
  } catch (e) {
    toast(`Could not copy the image: ${e.message ?? e}`);
  }
}

async function copySource() {
  const res = await renderExport();
  if (!res) return toast("Nothing to copy yet");
  await navigator.clipboard.writeText(res.text ?? res.data_url);
  toast(res.text ? `${res.format.toUpperCase()} source copied` : "Data URL copied");
}

/* ----------------------------------------------------------------- scan tab */

function wireScan() {
  const zone = els.dropzone;

  zone.addEventListener("click", (e) => {
    if (e.target.closest("button")) return;
    pickAndScan();
  });
  zone.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      pickAndScan();
    }
  });
  els["pick-file"].addEventListener("click", (e) => {
    e.stopPropagation();
    pickAndScan();
  });

  for (const ev of ["dragenter", "dragover"]) {
    zone.addEventListener(ev, (e) => {
      e.preventDefault();
      zone.classList.add("is-hot");
    });
  }
  for (const ev of ["dragleave", "drop"]) {
    zone.addEventListener(ev, () => zone.classList.remove("is-hot"));
  }
  zone.addEventListener("drop", async (e) => {
    e.preventDefault();
    const file = e.dataTransfer?.files?.[0];
    if (file) scanFile(file);
  });

  document.addEventListener("paste", (e) => {
    if ($("scan").hidden) return;
    const file = [...(e.clipboardData?.items ?? [])]
      .find((i) => i.type.startsWith("image/"))
      ?.getAsFile();
    if (file) scanFile(file);
  });

  els["camera-toggle"].addEventListener("click", (e) => {
    e.stopPropagation();
    state.camera ? stopCamera() : startCamera();
  });

  for (const id of ["scan-multiple", "scan-hard", "scan-formats"]) {
    els[id].addEventListener("change", () => {
      if (els["scan-preview"].src && !els["scan-preview"].hidden) rescanStill();
    });
  }
}

function scanOptions() {
  return {
    multiple: els["scan-multiple"].checked,
    try_harder: els["scan-hard"].checked,
    formats: [...els["scan-formats"].selectedOptions].map((o) => o.value),
  };
}

async function pickAndScan() {
  const dataUrl = await backend.openImage();
  if (dataUrl) showAndScan(dataUrl);
}

function scanFile(file) {
  const reader = new FileReader();
  reader.onload = () => showAndScan(String(reader.result));
  reader.readAsDataURL(file);
}

async function showAndScan(dataUrl) {
  stopCamera();
  els["scan-preview"].src = dataUrl;
  els["scan-preview"].hidden = false;
  els.dropzone.classList.add("has-media");
  await runScan({ image: dataUrl, options: scanOptions() });
}

function rescanStill() {
  runScan({ image: els["scan-preview"].src, options: scanOptions() });
}

async function runScan(request) {
  els["scan-status"].textContent = "Scanning…";
  try {
    const res = await backend.decode(request);
    showResults(res.results);
    els["scan-status"].textContent = res.count
      ? `Found ${res.count} symbol${res.count === 1 ? "" : "s"}.`
      : "No barcode found in this image.";
    return res.count;
  } catch (e) {
    els["scan-status"].textContent = String(e.message ?? e);
    return 0;
  }
}

function showResults(results) {
  if (!results.length) {
    const li = document.createElement("li");
    li.className = "results__empty";
    li.textContent = "Nothing found.";
    els.results.replaceChildren(li);
    return;
  }
  els.results.replaceChildren(
    ...results.map((r) => {
      const li = document.createElement("li");
      li.className = "result";

      const format = document.createElement("div");
      format.className = "result__format";
      format.textContent = r.format;

      const text = document.createElement("p");
      text.className = "result__text";
      text.textContent = r.text;

      const row = document.createElement("div");
      row.className = "row";

      const copy = document.createElement("button");
      copy.className = "btn";
      copy.type = "button";
      copy.textContent = "Copy";
      copy.addEventListener("click", async () => {
        await navigator.clipboard.writeText(r.text);
        toast("Copied");
      });
      row.append(copy);

      // Re-encoding a scanned payload is the most common next step.
      if (r.symbology) {
        const reuse = document.createElement("button");
        reuse.className = "btn";
        reuse.type = "button";
        reuse.textContent = "Open in Create";
        reuse.addEventListener("click", () => {
          els.data.value = r.text;
          els.symbology.value = r.symbology;
          applySymbologyConstraints();
          switchTab("create");
          refresh();
        });
        row.append(reuse);
      }

      li.append(format, text, row);
      return li;
    }),
  );
}

/* ------------------------------------------------------------------ camera */

async function startCamera() {
  if (!navigator.mediaDevices?.getUserMedia) {
    return toast("This build has no camera access; drop or paste an image instead");
  }
  try {
    state.camera = await navigator.mediaDevices.getUserMedia({
      video: { facingMode: "environment", width: { ideal: 1280 }, height: { ideal: 720 } },
    });
  } catch (e) {
    return toast(`Camera unavailable: ${e.message ?? e}`);
  }

  const video = els.camera;
  video.srcObject = state.camera;
  video.hidden = false;
  els["scan-preview"].hidden = true;
  els.dropzone.classList.add("has-media");
  els["camera-toggle"].textContent = "Stop camera";
  await video.play();
  els["scan-status"].textContent = "Point the camera at a barcode…";
  state.cameraLoop = setInterval(grabFrame, 400);
}

function stopCamera() {
  if (!state.camera) return;
  clearInterval(state.cameraLoop);
  state.cameraLoop = 0;
  for (const track of state.camera.getTracks()) track.stop();
  state.camera = null;
  els.camera.hidden = true;
  els.camera.srcObject = null;
  els["camera-toggle"].textContent = "Use camera";
  if (!els["scan-preview"].src) els.dropzone.classList.remove("has-media");
}

const frameCanvas = document.createElement("canvas");

async function grabFrame() {
  // Skip a tick rather than queueing work behind a slow decode.
  if (state.scanBusy) return;
  const video = els.camera;
  if (!video.videoWidth) return;

  state.scanBusy = true;
  try {
    // Downscale wide frames: decoding is resolution-bound and 960px is ample
    // for anything a webcam can actually resolve.
    const target = Math.min(960, video.videoWidth);
    const ratio = target / video.videoWidth;
    frameCanvas.width = target;
    frameCanvas.height = Math.round(video.videoHeight * ratio);
    const ctx = frameCanvas.getContext("2d", { willReadFrequently: true });
    ctx.drawImage(video, 0, 0, frameCanvas.width, frameCanvas.height);
    const pixels = ctx.getImageData(0, 0, frameCanvas.width, frameCanvas.height);

    let binary = "";
    const bytes = pixels.data;
    const chunk = 0x8000;
    for (let i = 0; i < bytes.length; i += chunk) {
      binary += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
    }

    const found = await runScan({
      frame: {
        base64: btoa(binary),
        width: frameCanvas.width,
        height: frameCanvas.height,
        greyscale: false,
      },
      options: { ...scanOptions(), try_harder: false },
    });
    if (found) stopCamera();
  } catch {
    // A dropped frame is not worth reporting; the next tick will try again.
  } finally {
    state.scanBusy = false;
  }
}

/* -------------------------------------------------------------------- tabs */

function switchTab(name) {
  for (const tab of document.querySelectorAll(".tab")) {
    const active = tab.dataset.tab === name;
    tab.classList.toggle("is-active", active);
    if (active) tab.setAttribute("aria-current", "page");
    else tab.removeAttribute("aria-current");
  }
  for (const panel of document.querySelectorAll("[data-panel]")) {
    panel.hidden = panel.dataset.panel !== name;
  }
  if (name !== "scan") stopCamera();
}

/* --------------------------------------------------------------------- API */

async function showApiStatus() {
  const info = await backend.apiInfo();
  const pill = els["api-pill"];
  pill.classList.toggle("is-live", info.running);
  els["api-pill-text"].textContent = info.running ? `API :${info.port}` : "API off";

  els["api-sheet-body"].textContent = info.running
    ? `The same functionality is available over HTTP at ${info.url}, for scripts and other tools. It listens on loopback only.`
    : "The JSON API is not running. Start it with `barq serve`.";

  els["api-sheet-example"].textContent = info.running
    ? [
        `# a PNG straight from the URL`,
        `curl "${info.url}/v1/encode?data=hello&format=png&scale=8" -o code.png`,
        ``,
        `# the full request, same body as the panel on the right`,
        `curl -X POST ${info.url}/v1/encode/raw \\`,
        `  -H 'content-type: application/json' \\`,
        `  -d '{"data":"hello","symbology":"qr","output":{"format":"svg"}}'`,
        ``,
        `# read one back`,
        `curl -X POST --data-binary @code.png ${info.url}/v1/decode/raw`,
        ``,
        `# what this build supports`,
        `curl ${info.url}/v1/capabilities`,
      ].join("\n")
    : "barq serve --port 8731";

  pill.addEventListener("click", () => els["api-sheet"].showModal());
}

/* -------------------------------------------------------------------- boot */

async function boot() {
  try {
    state.caps = await backend.capabilities();
  } catch (e) {
    setStage(null, `Could not reach the barq backend: ${e.message ?? e}`, true);
    return;
  }

  buildSymbologySelect();
  buildShapeSelects();
  buildFormatSelect();
  buildPresets();
  applySymbologyConstraints();
  syncOutputs();
  wireCreate();
  wireScan();

  for (const tab of document.querySelectorAll(".tab")) {
    tab.addEventListener("click", () => switchTab(tab.dataset.tab));
  }

  showApiStatus();
  refresh();
}

boot();
