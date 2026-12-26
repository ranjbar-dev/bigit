// The preview's part inside a page of the project's site (docs/AI_AGENTS.md §6.6). Runs before
// every other script of the page. It keeps the page in the preview, tells BGit's page
// (the parent frame) where the member is, and reports the element or area they select.
// Everything it sends is page content: BGit treats it as data.
(() => {
  "use strict";
  const own = document.currentScript;
  if (!own) return;
  const { parent: PARENT, site: SITE, family: FAMILY, state: STATE } = own.dataset;
  own.remove();
  const HERE = location.origin;
  const PREFIX = "/-bgit-preview/";

  // ------------------------------------------------------------- staying in the preview --
  const sibling = (host) =>
    !!FAMILY &&
    FAMILY.includes(".") &&
    (host === FAMILY || host.endsWith("." + FAMILY));
  /** Where a request of the page goes: the site and its sibling hosts through the preview. */
  const route = (input) => {
    let url;
    try {
      url = new URL(input, document.baseURI);
    } catch {
      return input;
    }
    if (!SITE || !/^https?:$/.test(url.protocol)) return input;
    if (url.origin === HERE || url.origin === PARENT) return input;
    const site = new URL(SITE);
    if (url.host === site.host)
      return HERE + url.pathname + url.search + url.hash;
    if (url.protocol === "https:" && !url.port && sibling(url.hostname))
      return HERE + PREFIX + "to/" + url.hostname + url.pathname + url.search;
    return input;
  };
  if (SITE) {
    const { fetch } = window;
    window.fetch = function (input, init) {
      const plain = !(input instanceof Request);
      const url = plain ? String(input) : input.url;
      const to = route(url);
      const target = plain ? to : to === url ? input : new Request(to, input);
      const credentials = init?.credentials ?? (plain ? "" : input.credentials);
      // Without credentials the browser would leave out the preview's own cookie
      // too: it is sent, and the proxy leaves the site's cookies out instead.
      if (credentials === "omit" && new URL(to, document.baseURI).origin === HERE) {
        const headers = new Headers(
          init?.headers ?? (plain ? undefined : input.headers),
        );
        headers.set("x-bgit-preview-anonymous", "1");
        return fetch.call(this, target, {
          ...init,
          credentials: "same-origin",
          headers,
        });
      }
      return fetch.call(this, target, init);
    };
    const { open } = XMLHttpRequest.prototype;
    XMLHttpRequest.prototype.open = function (method, url, ...rest) {
      return open.call(this, method, route(String(url)), ...rest);
    };
    const { sendBeacon } = Navigator.prototype;
    if (sendBeacon)
      Navigator.prototype.sendBeacon = function (url, data) {
        return sendBeacon.call(this, route(String(url)), data);
      };
  }

  // Only the frame BGit opened talks to it; frames inside the page stay quiet.
  if (window.parent === window || window.parent !== window.top) return;
  const send = (type, data) => {
    window.parent.postMessage({ bgit: "preview", type, ...data }, PARENT);
  };
  if (STATE) {
    send("state", { state: STATE });
    return;
  }

  addEventListener(
    "click",
    (event) => {
      if (event.defaultPrevented || event.button !== 0) return;
      const link = event.composedPath().find((n) => n instanceof HTMLAnchorElement);
      if (!link || !link.href || link.hasAttribute("download")) return;
      if (!/^https?:$/.test(link.protocol)) return;
      const to = route(link.href);
      if (new URL(to).origin === HERE) {
        if (to !== link.href) link.href = to;
        // These would replace BGit's page, which the frame may not do.
        if (/^_(top|parent)$/.test(link.target)) link.target = "_self";
      } else if (!link.target || /^_(top|parent|self)$/.test(link.target)) {
        // Other sites refuse to be framed.
        event.preventDefault();
        window.open(link.href, "_blank", "noopener");
      }
    },
    true,
  );

  // ------------------------------------------------------------------ where the page is --
  const cut = (text, bytes) => {
    let out = String(text)
      // Control characters are refused by the server.
      // eslint-disable-next-line no-control-regex
      .replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/g, " ")
      .slice(0, bytes);
    const size = (s) => new TextEncoder().encode(s).length;
    while (size(out) > bytes)
      out = out.slice(0, Math.floor((out.length * bytes) / size(out)));
    // Never half a surrogate pair.
    return out.replace(/[\ud800-\udbff]$/, "");
  };
  const oneLine = (text, bytes) =>
    cut(String(text ?? "").replace(/\s+/g, " ").trim(), bytes);
  const place = () => ({
    path: cut(location.pathname + location.search, 2000),
    title: oneLine(document.title, 280),
  });
  let told = "";
  const tell = () => {
    const now = place();
    const key = now.path + "\n" + now.title;
    if (key === told) return;
    told = key;
    send("page", now);
    drawMarks();
  };
  for (const name of ["pushState", "replaceState"]) {
    const original = history[name];
    history[name] = function (...args) {
      const result = original.apply(this, args);
      setTimeout(tell, 50);
      return result;
    };
  }
  addEventListener("popstate", () => setTimeout(tell, 50));
  addEventListener("hashchange", tell);
  addEventListener("DOMContentLoaded", tell);
  addEventListener("load", () => {
    told = "";
    tell();
    setTimeout(tell, 1000);
  });

  // ------------------------------------------------------------------ describing elements --
  const quote = (text) => CSS.escape(text);
  const only = (selector) => {
    try {
      return document.querySelectorAll(selector).length === 1;
    } catch {
      return false;
    }
  };
  /** Names written by people, not by a build step (`css-1x2y3z`, `sc-aBcDeF`, `_3xk2f`). */
  const readable = (name) =>
    name.length < 40 && !/\d{3,}|^(css|sc|jsx|emotion)-|^_|[A-Z].*\d|:/.test(name);
  function selectorOf(element) {
    const parts = [];
    let node = element;
    while (node && node.nodeType === 1 && parts.length < 10) {
      const tag = node.localName;
      if (node === document.body || node === document.documentElement) {
        parts.unshift(tag);
        break;
      }
      const test =
        node.getAttribute("data-testid") ?? node.getAttribute("data-test");
      let part =
        node.id && readable(node.id)
          ? "#" + quote(node.id)
          : test
            ? "[" +
              (node.hasAttribute("data-testid") ? "data-testid" : "data-test") +
              '="' +
              quote(test) +
              '"]'
            : "";
      if (part && only(part)) {
        parts.unshift(part);
        break;
      }
      const names = [...node.classList].filter(readable).slice(0, 3);
      part = quote(tag) + names.map((n) => "." + quote(n)).join("");
      const same = node.parentElement
        ? [...node.parentElement.children].filter((n) => n.localName === tag)
        : [];
      if (same.length > 1)
        part += ":nth-of-type(" + String(same.indexOf(node) + 1) + ")";
      parts.unshift(part);
      if (parts.length > 1 && only(parts.join(" > "))) break;
      node = node.parentElement;
    }
    return cut(parts.join(" > "), 1000);
  }
  const words = (element) =>
    element.innerText ||
    element.getAttribute("aria-label") ||
    element.getAttribute("alt") ||
    element.getAttribute("title") ||
    element.getAttribute("placeholder") ||
    "";
  function labelOf(element) {
    const name = [...element.classList].find(readable);
    const text = oneLine(words(element), 60);
    return oneLine(
      element.localName +
        (element.id && readable(element.id)
          ? "#" + element.id
          : name
            ? "." + name
            : "") +
        (text ? ' "' + text + '"' : ""),
      280,
    );
  }
  function htmlOf(element) {
    const copy = element.cloneNode(true);
    for (const node of [copy, ...copy.querySelectorAll("*")]) {
      if (/^(script|style|noscript|template)$/.test(node.localName)) {
        if (node !== copy) node.remove();
        continue;
      }
      for (const { name, value } of [...node.attributes]) {
        // What people typed stays in the page.
        if (name === "value" || name === "nonce" || /^on/.test(name))
          node.removeAttribute(name);
        else if (value.length > 300)
          node.setAttribute(name, value.slice(0, 120) + "…");
      }
      if (node.localName === "textarea") node.textContent = "";
      if (node.localName === "path") node.removeAttribute("d");
    }
    return cut(copy.outerHTML.replace(/\n\s*\n/g, "\n"), 4000);
  }
  const STYLES =
    "display position width height color background-color background-image font-family font-size font-weight line-height letter-spacing text-align text-transform margin padding gap border border-radius box-shadow opacity object-fit flex-direction justify-content align-items grid-template-columns z-index".split(
      " ",
    );
  const DULL =
    /^(none|normal|auto|static|0px|0|1|start|stretch|row|fill|rgba\(0, 0, 0, 0\)|0px none .*)$/;
  function stylesOf(element) {
    const computed = getComputedStyle(element);
    return cut(
      STYLES.map((name) => [name, computed.getPropertyValue(name)])
        .filter(([, value]) => value && !DULL.test(value))
        .map(([name, value]) => name + ": " + value.slice(0, 160) + ";")
        .join("\n"),
      2000,
    );
  }
  const whole = (n) => Math.max(-1e6, Math.min(1e7, Math.round(n)));
  const onPage = (box) => ({
    x: whole(box.left + scrollX),
    y: whole(box.top + scrollY),
    width: Math.max(0, whole(box.width)),
    height: Math.max(0, whole(box.height)),
  });
  function report(kind, element, box, elements) {
    send("picked", {
      ...place(),
      kind,
      selector: selectorOf(element),
      label:
        kind === "area" ? "area in " + labelOf(element) : labelOf(element),
      text: oneLine(kind === "area" ? "" : words(element), 1000),
      html: kind === "area" ? "" : htmlOf(element),
      styles: kind === "area" ? "" : stylesOf(element),
      elements,
      rect: onPage(box),
      // Where it is on the screen now, for BGit's note form.
      view: {
        x: Math.round(box.left),
        y: Math.round(box.top),
        width: Math.round(box.width),
        height: Math.round(box.height),
      },
      viewport_width: Math.min(innerWidth, 100000),
      viewport_height: Math.min(innerHeight, 100000),
    });
  }

  // --------------------------------------------------------------------------- the overlay --
  const COLOR = "#4f46e5";
  const host = document.createElement("div");
  host.style.cssText =
    "all:initial!important;position:fixed!important;inset:0!important;z-index:2147483647!important;pointer-events:none!important;display:block!important";
  const root = host.attachShadow({ mode: "closed" });
  root.innerHTML = `<style>
    :host { all: initial }
    #glass { position: fixed; inset: 0; display: none; pointer-events: auto; cursor: crosshair }
    #box { position: fixed; display: none; box-sizing: border-box; border: 2px solid ${COLOR};
      background: rgb(79 70 229 / .12); border-radius: 3px; pointer-events: none }
    #name { position: fixed; display: none; max-width: 80vw; overflow: hidden; white-space: nowrap;
      text-overflow: ellipsis; padding: 2px 6px; border-radius: 4px; background: ${COLOR}; color: #fff;
      font: 12px/18px ui-monospace, monospace; pointer-events: none }
    .mark { position: fixed; min-width: 22px; height: 22px; box-sizing: border-box; padding: 0 5px;
      border: 2px solid #fff; border-radius: 11px 11px 11px 2px; background: ${COLOR}; color: #fff;
      font: 700 12px/18px system-ui, sans-serif; text-align: center;
      box-shadow: 0 1px 4px rgb(0 0 0 / .4); pointer-events: none }
  </style><div id="glass"></div><div id="box"></div><div id="name"></div><div id="marks"></div>`;
  const glass = root.getElementById("glass");
  const frame = root.getElementById("box");
  const name = root.getElementById("name");
  const list = root.getElementById("marks");
  const attach = () => {
    if (!host.isConnected) document.documentElement?.append(host);
  };

  let mode = "browse";
  /** @type {Element | null} */
  let target = null;
  let start = null;
  let area = null;

  const under = (x, y) => {
    glass.style.pointerEvents = "none";
    let found = document.elementFromPoint(x, y);
    while (found?.shadowRoot) {
      const inner = found.shadowRoot.elementFromPoint(x, y);
      if (!inner || inner === found) break;
      found = inner;
    }
    glass.style.pointerEvents = "";
    return found && found !== host ? found : null;
  };
  function show(box, text) {
    if (!box) {
      frame.style.display = name.style.display = "none";
      return;
    }
    Object.assign(frame.style, {
      display: "block",
      left: box.left + "px",
      top: box.top + "px",
      width: box.width + "px",
      height: box.height + "px",
    });
    name.textContent = text;
    Object.assign(name.style, {
      display: text ? "block" : "none",
      left: Math.max(4, Math.min(box.left, innerWidth - 120)) + "px",
      top: (box.top > 26 ? box.top - 24 : Math.min(box.bottom + 4, innerHeight - 26)) + "px",
    });
  }
  const hover = (element) => {
    target = element;
    if (!element) return show(null);
    const box = element.getBoundingClientRect();
    show(
      box,
      labelOf(element) +
        "  " +
        String(Math.round(box.width)) +
        "×" +
        String(Math.round(box.height)),
    );
  };
  function setMode(next) {
    mode = next;
    target = start = area = null;
    show(null);
    attach();
    glass.style.display = mode === "browse" ? "none" : "block";
    // A finger scrolls the page unless it draws an area.
    glass.style.touchAction = mode === "area" ? "none" : "auto";
  }
  function pickArea(box) {
    const inside = [];
    const outer = { left: box.left - 4, top: box.top - 4, right: box.right + 4, bottom: box.bottom + 4 };
    const around =
      [
        [box.left + box.width / 2, box.top + box.height / 2],
        [box.left + 2, box.top + 2],
        [box.right - 2, box.bottom - 2],
      ]
        .map(([x, y]) => under(x, y))
        .filter(Boolean)
        .map((node) => {
          // Grow until the element holds the whole area.
          while (node.parentElement) {
            const b = node.getBoundingClientRect();
            if (
              b.left <= box.left + 4 && b.top <= box.top + 4 &&
              b.right >= box.right - 4 && b.bottom >= box.bottom - 4
            )
              break;
            node = node.parentElement;
          }
          return node;
        })[0] ?? document.body;
    const walk = (node) => {
      for (const child of node.children) {
        if (inside.length >= 12) return;
        if (child === host || /^(script|style|link|meta)$/.test(child.localName)) continue;
        const b = child.getBoundingClientRect();
        if (!b.width || !b.height) {
          walk(child);
          continue;
        }
        if (b.right < box.left || b.left > box.right || b.bottom < box.top || b.top > box.bottom)
          continue;
        if (
          b.left >= outer.left && b.top >= outer.top &&
          b.right <= outer.right && b.bottom <= outer.bottom
        )
          inside.push(oneLine(selectorOf(child) + " — " + labelOf(child), 290));
        else walk(child);
      }
    };
    walk(around);
    report("area", around, box, inside);
  }
  const rect = (a, b) =>
    new DOMRect(
      Math.min(a.x, b.x),
      Math.min(a.y, b.y),
      Math.abs(a.x - b.x),
      Math.abs(a.y - b.y),
    );
  const drags = (event) => mode === "area" || event.pointerType === "mouse";

  glass.addEventListener("pointerdown", (event) => {
    if (event.button !== 0) return;
    start = { x: event.clientX, y: event.clientY };
    area = null;
    if (drags(event)) {
      glass.setPointerCapture(event.pointerId);
      event.preventDefault();
    }
    focus();
  });
  glass.addEventListener("pointermove", (event) => {
    if (start && drags(event)) {
      const box = rect(start, { x: event.clientX, y: event.clientY });
      if (area || box.width > 8 || box.height > 8) {
        area = box;
        show(box, String(Math.round(box.width)) + "×" + String(Math.round(box.height)));
        return;
      }
    }
    if (mode === "element" && !area) hover(under(event.clientX, event.clientY));
  });
  glass.addEventListener("pointerup", (event) => {
    if (!start) return;
    const drawn = area;
    start = area = null;
    if (drawn && drawn.width > 8 && drawn.height > 8) {
      pickArea(drawn);
      return;
    }
    if (mode !== "element") return show(null);
    hover(under(event.clientX, event.clientY));
    if (target) report("element", target, target.getBoundingClientRect(), []);
  });
  glass.addEventListener("pointercancel", () => {
    start = area = null;
    show(null);
  });
  glass.addEventListener("pointerleave", () => {
    if (!start) show(null);
  });
  for (const type of ["click", "dblclick", "contextmenu", "mousedown", "mouseup"])
    glass.addEventListener(type, (event) => {
      event.preventDefault();
      event.stopPropagation();
    });
  addEventListener(
    "keydown",
    (event) => {
      if (mode === "browse") return;
      const move =
        event.key === "ArrowUp"
          ? target?.parentElement
          : event.key === "ArrowDown"
            ? target?.firstElementChild
            : event.key === "ArrowLeft"
              ? target?.previousElementSibling
              : event.key === "ArrowRight"
                ? target?.nextElementSibling
                : undefined;
      if (event.key === "Escape") send("cancel", {});
      else if (event.key === "Enter" && target)
        report("element", target, target.getBoundingClientRect(), []);
      else if (event.key.startsWith("Arrow")) {
        if (!target) hover(document.body?.firstElementChild ?? null);
        else if (move && move !== host && move !== document.documentElement) {
          move.scrollIntoView({ block: "nearest" });
          hover(move);
        }
      } else return;
      event.preventDefault();
      event.stopImmediatePropagation();
    },
    true,
  );

  // ------------------------------------------------------------------- notes on the page --
  /** @type {{ number: number; path: string; selector: string; kind: string; rect: { x: number; y: number } }[]} */
  let marks = [];
  function drawMarks() {
    list.textContent = "";
    const here = place().path;
    for (const mark of marks) {
      if (mark.path !== here) continue;
      let found = null;
      try {
        found = mark.kind === "element" ? document.querySelector(mark.selector) : null;
      } catch {
        // A selector the page no longer understands: its old place serves.
      }
      const box = found?.getBoundingClientRect();
      const x = box?.width ? box.left : mark.rect.x - scrollX;
      const y = box?.height ? box.top : mark.rect.y - scrollY;
      if (y < -30 || y > innerHeight + 30) continue;
      const pin = document.createElement("div");
      pin.className = "mark";
      pin.textContent = String(mark.number);
      pin.style.left = Math.max(2, Math.min(x - 8, innerWidth - 26)) + "px";
      pin.style.top = Math.max(2, y - 12) + "px";
      list.append(pin);
    }
  }
  let drawing = 0;
  const redraw = () => {
    if (!marks.length && mode === "browse") return;
    cancelAnimationFrame(drawing);
    drawing = requestAnimationFrame(() => {
      drawMarks();
      if (target && !start) hover(target.isConnected ? target : null);
    });
  };
  addEventListener("scroll", redraw, { capture: true, passive: true });
  addEventListener("resize", redraw);

  // ----------------------------------------------------------------------------- commands --
  addEventListener("message", (event) => {
    if (event.source !== window.parent || event.origin !== PARENT) return;
    const data = event.data;
    if (!data || data.bgit !== "chat") return;
    if (data.type === "mode" && /^(browse|element|area)$/.test(data.mode))
      setMode(data.mode);
    else if (data.type === "marks" && Array.isArray(data.marks)) {
      marks = data.marks;
      attach();
      drawMarks();
    } else if (data.type === "clear") {
      target = null;
      show(null);
    } else if (data.type === "back") history.back();
    else if (data.type === "forward") history.forward();
    else if (data.type === "reload") location.reload();
    else if (data.type === "go" && typeof data.path === "string") {
      const to = new URL(data.path, HERE);
      if (to.origin === HERE) location.replace(to);
    }
  });
  attach();
  addEventListener("DOMContentLoaded", attach);
  send("ready", place());
})();
