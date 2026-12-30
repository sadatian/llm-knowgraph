//! Zero-dependency safe DOM helpers preventing XSS sinks under strict CSP (`script-src 'self'`).

const URL_ATTRS = new Set(["href", "src", "formaction", "action", "poster", "xlink:href"]);

/**
 * Sanitize URL attribute values.
 * Permits `https:`, `http:`, `mailto:`, `#anchors`, and single-slash relative paths (`/foo`).
 * Explicitly rejects protocol-relative URLs (`//evil.com`), `javascript:`, `data:`, and `vbscript:`.
 */
export function sanitizeUrl(val) {
  const s = String(val ?? "").trim();
  if (!s || s.startsWith("//")) return null;
  if (/^(https?:|mailto:|#)/i.test(s)) return s;
  if (s.startsWith("/") && !s.startsWith("//")) return s;
  return null;
}

/**
 * Create an element with safe attributes and child nodes/strings.
 * String children are always appended via `document.createTextNode(...)`.
 */
export function el(tag, attrs = null, ...children) {
  const node = document.createElement(tag);
  if (attrs) {
    for (const [key, val] of Object.entries(attrs)) {
      if (val === null || val === undefined || val === false) continue;
      const lowerKey = key.toLowerCase();
      if (key === "class" || key === "className") {
        node.className = String(val);
      } else if (key === "dataset" && typeof val === "object") {
        for (const [dk, dv] of Object.entries(val)) {
          if (dv !== null && dv !== undefined) {
            node.dataset[dk] = String(dv);
          }
        }
      } else if (lowerKey.startsWith("on")) {
        if (typeof val === "function") {
          node.addEventListener(lowerKey.slice(2), val);
        }
        continue;
      } else if (lowerKey === "srcdoc") {
        continue;
      } else if (URL_ATTRS.has(lowerKey)) {
        const safeUrl = sanitizeUrl(val);
        if (safeUrl) {
          if (lowerKey === "xlink:href") {
            node.setAttributeNS("http://www.w3.org/1999/xlink", "xlink:href", safeUrl);
          } else {
            node.setAttribute(key, safeUrl);
          }
        }
        continue;
      } else if (val === true) {
        node.setAttribute(key, "");
      } else {
        node.setAttribute(key, String(val));
      }
    }
  }
  for (const child of children.flat()) {
    if (child === null || child === undefined || child === false) continue;
    node.appendChild(
      child instanceof Node ? child : document.createTextNode(String(child)),
    );
  }
  return node;
}

/**
 * Replace all children of `target` safely without HTML parsing sinks.
 */
export function replaceChildrenSafe(target, ...children) {
  if (!target) return;
  const nodes = children
    .flat()
    .filter((c) => c !== null && c !== undefined && c !== false)
    .map((c) => (c instanceof Node ? c : document.createTextNode(String(c))));
  target.replaceChildren(...nodes);
}
