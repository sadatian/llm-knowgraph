//! Zero-dependency safe DOM helpers to replace raw innerHTML string interpolation (Task 10.2.1).
//! Strict CSP compatible (`script-src 'self'`).

/**
 * Create an element with safe attributes and child nodes/strings.
 * String children are always appended via `document.createTextNode(...)`.
 */
export function el(tag, attrs = null, ...children) {
  const node = document.createElement(tag);
  if (attrs) {
    for (const [key, val] of Object.entries(attrs)) {
      if (val === null || val === undefined || val === false) continue;
      if (key === "class" || key === "className") {
        node.className = String(val);
      } else if (key === "dataset" && typeof val === "object") {
        for (const [dk, dv] of Object.entries(val)) {
          node.dataset[dk] = String(dv);
        }
      } else if (key.startsWith("on") && typeof val === "function") {
        node.addEventListener(key.slice(2).toLowerCase(), val);
      } else if (key === "href" || key === "src") {
        const s = String(val).trim();
        if (/^(https?:|mailto:|\/|#)/i.test(s)) {
          node.setAttribute(key, s);
        }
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
 * Replace all children of `target` safely without using `innerHTML`.
 */
export function replaceChildrenSafe(target, ...children) {
  if (!target) return;
  const nodes = children
    .flat()
    .filter((c) => c !== null && c !== undefined && c !== false)
    .map((c) => (c instanceof Node ? c : document.createTextNode(String(c))));
  target.replaceChildren(...nodes);
}
