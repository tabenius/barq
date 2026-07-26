// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * Transport shim.
 *
 * Inside the desktop app this talks over Tauri's IPC; opened in a plain
 * browser it falls back to the same JSON API the CLI serves. Both paths take
 * and return the identical request and response shapes, because both are
 * `barq-core::api` — so the UI never branches on which one is in use.
 */

const tauri = globalThis.__TAURI__;
export const isDesktop = Boolean(tauri?.core?.invoke);

/** Base URL for the HTTP fallback. Same-origin when served by the API itself. */
const httpBase = (() => {
  if (isDesktop) return null;
  const override = new URLSearchParams(location.search).get("api");
  if (override) return override.replace(/\/$/, "");
  // A `file://` page has no usable origin, so assume the default port.
  if (location.protocol === "file:") return "http://127.0.0.1:8731";
  return location.origin;
})();

async function http(path, body) {
  const res = await fetch(httpBase + path, {
    method: body === undefined ? "GET" : "POST",
    headers: body === undefined ? {} : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const payload = await res.json().catch(() => null);
  if (!res.ok) {
    throw new Error(payload?.error?.message ?? `${res.status} ${res.statusText}`);
  }
  return payload;
}

export async function capabilities() {
  return isDesktop
    ? tauri.core.invoke("barq_capabilities")
    : http("/v1/capabilities");
}

export async function encode(request) {
  return isDesktop
    ? tauri.core.invoke("barq_encode", { request })
    : http("/v1/encode", request);
}

export async function decode(request) {
  if (isDesktop) return tauri.core.invoke("barq_decode", { request });
  try {
    return await http("/v1/decode", request);
  } catch (e) {
    // The API answers "no barcode here" with a 404; the UI treats an empty
    // result set as a normal outcome, so normalise it here.
    if (/no barcode/i.test(e.message)) return { count: 0, results: [] };
    throw e;
  }
}

export async function apiInfo() {
  if (isDesktop) return tauri.core.invoke("barq_api_info");
  try {
    const health = await http("/healthz");
    return { running: true, url: httpBase, port: Number(new URL(httpBase).port) || null, version: health.version };
  } catch {
    return { running: false, url: null, port: null };
  }
}

/**
 * Save bytes to disk.
 *
 * The desktop path opens a native save dialog; the browser path falls back to
 * a download link, which is the closest thing a page is allowed to do.
 */
export async function save(suggestedName, base64Data, mime) {
  if (isDesktop) {
    return tauri.core.invoke("barq_save", { suggestedName, base64Data });
  }
  const link = document.createElement("a");
  link.href = `data:${mime};base64,${base64Data}`;
  link.download = suggestedName;
  document.body.append(link);
  link.click();
  link.remove();
  return suggestedName;
}

/** Pick an image and return it as a data URL, or null if cancelled. */
export async function openImage() {
  if (isDesktop) return tauri.core.invoke("barq_open_image");

  return new Promise((resolve) => {
    const input = document.createElement("input");
    input.type = "file";
    input.accept = "image/*";
    input.addEventListener("change", () => {
      const file = input.files?.[0];
      if (!file) return resolve(null);
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result));
      reader.onerror = () => resolve(null);
      reader.readAsDataURL(file);
    });
    input.addEventListener("cancel", () => resolve(null));
    input.click();
  });
}
