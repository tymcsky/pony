// Describes the page as text. Numbers in brackets stand for what can be used, and stay the same.
(() => {
  if (globalThis.pony) return;
  const SKIP = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "HEAD", "META", "LINK", "TITLE", "BR"]);
  const FIELDS = new Set(["INPUT", "SELECT", "TEXTAREA"]);
  const ROLES = new Set(["button", "link", "checkbox", "radio", "tab", "menuitem", "switch", "option", "slider", "textbox", "combobox", "treeitem", "gridcell"]);
  const numbers = new WeakMap();
  const elements = new Map();
  let next = 1;

  const clean = (text) => (text || "").replace(/\s+/g, " ").trim();
  const cut = (text, max) => (text.length > max ? text.slice(0, max) + "…" : text);
  const styleOf = (el) => el.ownerDocument.defaultView.getComputedStyle(el);

  function isVisible(el) {
    if (el.checkVisibility && !el.checkVisibility({ visibilityProperty: true, opacityProperty: true })) return false;
    return true;
  }
  function hasArea(el) {
    const box = el.getBoundingClientRect();
    return box.width > 0 && box.height > 0;
  }
  function isUsable(el) {
    if (FIELDS.has(el.tagName)) return el.type !== "hidden";
    if (["BUTTON", "SUMMARY", "CANVAS", "VIDEO", "AUDIO"].includes(el.tagName)) return true;
    if (el.tagName === "A") return el.hasAttribute("href") || el.onclick !== null;
    if (ROLES.has(el.getAttribute("role"))) return true;
    if (el.hasAttribute("onclick") || (el.isContentEditable && !el.parentElement?.isContentEditable)) return true;
    if (el.tabIndex >= 0 && el.hasAttribute("tabindex")) return true;
    const parent = el.parentElement;
    return styleOf(el).cursor === "pointer" && (!parent || styleOf(parent).cursor !== "pointer") && !el.closest("label");
  }
  function numberOf(el) {
    if (!numbers.has(el)) {
      numbers.set(el, next);
      elements.set(next, new WeakRef(el));
      next += 1;
    }
    return numbers.get(el);
  }
  function nameOf(el) {
    const by = el.getAttribute("aria-labelledby");
    const labelled = by && clean(by.split(/\s+/).map((id) => el.ownerDocument.getElementById(id)?.textContent || "").join(" "));
    const label = !labelled && el.labels && el.labels.length ? clean([...el.labels].map((l) => l.innerText).join(" ")) : "";
    const own = FIELDS.has(el.tagName) ? "" : clean(el.innerText);
    const alt = own ? "" : clean([...el.querySelectorAll("img[alt], svg title")].map((i) => i.alt || i.textContent).join(" "));
    const button = el.tagName === "INPUT" && ["button", "submit", "reset"].includes(el.type) ? el.value || el.type : "";
    return labelled || clean(el.getAttribute("aria-label")) || label || own || button || clean(el.placeholder) || alt || clean(el.title) || clean(el.name) || clean(el.id);
  }
  function kindOf(el) {
    const role = el.getAttribute("role");
    if (role) return role;
    switch (el.tagName) {
      case "A": return "link";
      case "BUTTON": case "SUMMARY": return "button";
      case "SELECT": return "list";
      case "TEXTAREA": return "text field";
      case "CANVAS": case "VIDEO": case "AUDIO": return el.tagName.toLowerCase();
      case "INPUT":
        if (["button", "submit", "reset", "image"].includes(el.type)) return "button";
        if (["checkbox", "radio", "file", "color", "range", "date"].includes(el.type)) return el.type;
        return "text field";
    }
    return el.isContentEditable ? "text field" : "clickable";
  }
  function describe(el) {
    const parts = [`[${numberOf(el)}] ${kindOf(el)}`];
    const name = cut(nameOf(el), 100);
    if (name) parts.push(JSON.stringify(name));
    if (el.tagName === "CANVAS") {
      const box = el.getBoundingClientRect();
      parts.push(`${Math.round(box.width)}x${Math.round(box.height)} at ${Math.round(box.x)},${Math.round(box.y)}`);
      if (!box.width || !box.height) parts.push("(it has no size, so it cannot be seen)");
    }
    if (el.type === "checkbox" || el.type === "radio") parts.push(el.checked ? "(on)" : "(off)");
    else if (el.type === "password") parts.push(el.value ? "(filled in)" : "(empty)");
    else if (el.tagName === "SELECT") parts.push(`= ${JSON.stringify(clean(el.selectedOptions[0]?.text))} of ${cut([...el.options].map((o) => clean(o.text)).join(", "), 150)}`);
    else if (FIELDS.has(el.tagName) && kindOf(el) !== "button") parts.push(el.value ? `= ${JSON.stringify(cut(el.value, 100))}` : "(empty)");
    for (const state of ["aria-checked", "aria-selected", "aria-expanded", "aria-pressed"]) {
      if (el.getAttribute(state) === "true") parts.push(`(${state.slice(5)})`);
    }
    if (el.disabled || el.getAttribute("aria-disabled") === "true") parts.push("(disabled)");
    if (el === el.ownerDocument.activeElement) parts.push("(has the focus)");
    return parts.join(" ");
  }

  function outline(max) {
    const lines = [];
    let line = "";
    let length = 0;
    let full = false;
    const flush = () => {
      const text = clean(line);
      line = "";
      if (!text) return;
      // A long list of the same thing tells nothing new.
      if (lines.length && lines[lines.length - 1] === text) return;
      length += text.length + 1;
      if (length > max) full = true;
      else lines.push(cut(text, 600));
    };
    const walk = (node) => {
      if (full) return;
      if (node.nodeType === 3) {
        line += node.data;
        return;
      }
      if (node.nodeType !== 1 || SKIP.has(node.tagName)) return;
      if (!isVisible(node)) return;
      const tag = node.tagName.toUpperCase();
      const display = styleOf(node).display;
      const block = !display.startsWith("inline") && display !== "contents";
      if (isUsable(node) && (hasArea(node) || tag === "CANVAS")) {
        const large = !FIELDS.has(tag) && !["BUTTON", "A", "SUMMARY"].includes(tag) && node.querySelector("button, a[href], input, select, textarea, canvas");
        if (block || tag === "CANVAS") flush();
        line += ` ${describe(node)} `;
        if (block || tag === "CANVAS") flush();
        if (!large) return;
      }
      if (tag === "IMG") {
        const broken = node.complete && node.naturalWidth === 0 && node.getAttribute("src");
        const name = clean(node.alt) || (node.getAttribute("src") || "").split(/[?#]/)[0].split("/").pop();
        line += ` (image ${JSON.stringify(cut(name, 80))}${broken ? ", which could not be loaded" : ""}) `;
        return;
      }
      if (tag === "SVG") {
        line += ` (drawing${node.getAttribute("aria-label") ? " " + JSON.stringify(node.getAttribute("aria-label")) : ""}) `;
        return;
      }
      if (tag === "IFRAME") {
        flush();
        let inner = null;
        try { inner = node.contentDocument; } catch {}
        line = `(a frame with ${node.src || "a page"}${inner && inner.body ? ":" : ", whose content is not shown here"})`;
        flush();
        if (inner && inner.body) walk(inner.body);
        flush();
        return;
      }
      if (block) flush();
      if (/^H[1-6]$/.test(tag)) line += "#".repeat(+tag[1]) + " ";
      if (tag === "LI") line += "- ";
      const children = node.shadowRoot ? node.shadowRoot.childNodes : tag === "SLOT" && node.assignedNodes().length ? node.assignedNodes() : node.childNodes;
      for (const child of children) walk(child);
      if (tag === "TD" || tag === "TH") line += " | ";
      if (block && !["TD", "TH"].includes(tag)) flush();
    };
    if (document.body) walk(document.body);
    flush();
    return { lines, full };
  }

  function look(max) {
    const { lines, full } = outline(max);
    const root = document.scrollingElement || document.documentElement;
    const facts = {
      title: document.title,
      url: location.href,
      width: innerWidth,
      height: innerHeight,
      pageWidth: root.scrollWidth,
      pageHeight: root.scrollHeight,
      scroll: Math.round(root.scrollTop),
      lines,
      full,
      canvas: !!document.querySelector("canvas"),
      locked: !document.dispatchEvent(new Event("pony:caught", { cancelable: true })),
    };
    if (root.scrollWidth > innerWidth + 1) {
      // Say what sticks out, which is the hard part to find.
      let widest = null;
      for (const el of document.querySelectorAll("body *")) {
        const right = el.getBoundingClientRect().right;
        if (right > innerWidth + 1 && (!widest || right > widest.right)) widest = { el, right };
      }
      if (widest) {
        const el = widest.el;
        facts.widest = el.tagName.toLowerCase() + (el.id ? "#" + el.id : "") + [...el.classList].map((c) => "." + c).join("");
      }
    }
    return facts;
  }

  // Everything a person could mean by a text, the best match first.
  function byText(text) {
    const wanted = clean(text).toLowerCase();
    const all = [];
    const collect = (root) => {
      for (const el of root.querySelectorAll("*")) {
        if (el.shadowRoot) collect(el.shadowRoot);
        if (SKIP.has(el.tagName) || !isVisible(el) || !hasArea(el)) continue;
        all.push(el);
      }
    };
    collect(document);
    const usable = all.filter(isUsable);
    const named = usable.map((el) => [el, nameOf(el).toLowerCase()]);
    const exact = named.filter(([, name]) => name === wanted);
    if (exact.length) return exact.map(([el]) => el);
    const part = named.filter(([, name]) => name.includes(wanted));
    if (part.length) return part.sort((a, b) => a[1].length - b[1].length).map(([el]) => el);
    const plain = all.map((el) => [el, clean(el.innerText).toLowerCase()]).filter(([, name]) => name.includes(wanted));
    return plain.sort((a, b) => a[1].length - b[1].length || (a[0].contains(b[0]) ? 1 : -1)).slice(0, 1).map(([el]) => el);
  }

  function find(target) {
    const number = /^\[?(\d+)\]?$/.exec(target.trim());
    if (number) {
      const el = elements.get(+number[1])?.deref();
      if (!el) return { error: `There is no [${number[1]}] on this page.` };
      if (!el.isConnected) return { error: `[${number[1]}] is gone from the page. Look again with an empty list of steps.` };
      return { el, count: 1 };
    }
    let found = [];
    if (/^[#.\[]|^\w+[#.\[]/.test(target)) {
      try { found = [...document.querySelectorAll(target)]; } catch {}
    }
    if (!found.length) found = byText(target);
    if (!found.length) return { error: `Nothing on the page can be seen that is called ${JSON.stringify(target)}.` };
    return { el: found[0], count: found.length };
  }

  // Where to click for a target, and what is in the way.
  function place(target) {
    const { el, count, error } = find(target);
    if (error) return { error };
    el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    const box = el.getBoundingClientRect();
    if (!box.width || !box.height) return { error: `${describe(el)} has no size, so nobody can click it.` };
    let x = box.x + box.width / 2;
    let y = box.y + box.height / 2;
    let hit = el.ownerDocument.elementFromPoint(x, y);
    while (hit && hit.shadowRoot && hit.shadowRoot.elementFromPoint(x, y) !== hit) hit = hit.shadowRoot.elementFromPoint(x, y);
    const related = !hit || el.contains(hit) || hit.contains(el) || (hit.closest && hit.closest("label")?.control === el) || el.getRootNode() !== hit.getRootNode();
    const cover = related ? null : hit.tagName.toLowerCase() + (hit.id ? "#" + hit.id : "") + (hit.classList.length ? "." + [...hit.classList].join(".") : "");
    for (let win = el.ownerDocument.defaultView; win !== window && win.frameElement; win = win.parent) {
      const frame = win.frameElement.getBoundingClientRect();
      x += frame.x; y += frame.y;
    }
    return { x, y, what: describe(el), count, cover, disabled: !!el.disabled };
  }

  // Gets a field ready for typing. A list is set at once.
  function focus(target, value) {
    const { el, error } = find(target);
    if (error) return { error };
    if (el.disabled) return { error: `${describe(el)} is disabled.` };
    if (el.tagName === "SELECT") {
      const wanted = clean(value).toLowerCase();
      const option = [...el.options].find((o) => clean(o.text).toLowerCase() === wanted || o.value.toLowerCase() === wanted);
      if (!option) return { error: `${describe(el)} has no entry ${JSON.stringify(value)}.` };
      el.value = option.value;
    } else if (el.tagName === "INPUT" && ["range", "color", "date", "time", "datetime-local", "month", "week"].includes(el.type)) {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(el, value);
    } else {
      el.scrollIntoView({ block: "center", behavior: "instant" });
      el.focus();
      if (el.select) el.select();
      else if (el.isContentEditable) getSelection().selectAllChildren(el);
      else return { error: `${describe(el)} takes no text.` };
      return { what: describe(el), done: false };
    }
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
    return { what: describe(el), done: true };
  }

  globalThis.pony = { look, place, focus };
})();
