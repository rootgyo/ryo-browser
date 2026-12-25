#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    error::Error,
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use url::Url;
#[cfg(target_os = "windows")]
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CoTaskMemPWSTR, FaviconChangedEventHandler,
    Microsoft::Web::WebView2::Win32::COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
    WebMessageReceivedEventHandler,
};
#[cfg(target_os = "windows")]
use windows::{
    core::{Interface, PWSTR},
    Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_LBUTTON, VK_MENU, VK_SHIFT},
};
#[cfg(target_os = "windows")]
use winit::platform::windows::IconExtWindows;
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    window::{Fullscreen, ResizeDirection, Window},
};
#[cfg(target_os = "windows")]
use wry::WebViewExtWindows;
use wry::{
    dpi::{LogicalPosition, LogicalSize},
    NewWindowResponse, PageLoadEvent, PermissionResponse, Rect, WebContext, WebView,
    WebViewBuilder,
};

const APP_TITLE: &str = "Ryo";
const HOME_URL: &str = "about:blank";
const SETTINGS_URL: &str = "ryo://settings";
const TOOLBAR_HEIGHT: f64 = 110.0;
const COMPACT_TOOLBAR_HEIGHT: f64 = 94.0;
const MAX_HISTORY_ENTRIES: usize = 500;
const MAX_SEARCH_ENTRIES: usize = 100;

const RESIZE_HANDLES_SCRIPT_TEMPLATE: &str = r#"
(() => {
  if (window.top !== window) return;
  const includeTop = __INCLUDE_TOP__;
  const includeBottom = __INCLUDE_BOTTOM__;
  const edge = 8;
  const cursors = {
    north: "ns-resize", south: "ns-resize", east: "ew-resize", west: "ew-resize",
    "north-east": "nesw-resize", "south-west": "nesw-resize",
    "north-west": "nwse-resize", "south-east": "nwse-resize"
  };
  let cursorTarget = null;
  let previousCursor = "";
  const resetCursor = () => {
    if (!cursorTarget) return;
    cursorTarget.style.cursor = previousCursor;
    cursorTarget = null;
    previousCursor = "";
  };
  const setCursor = (target, cursor) => {
    if (!cursor) {
      resetCursor();
      return;
    }
    const element = target && target.style ? target : document.documentElement;
    if (cursorTarget !== element) {
      resetCursor();
      cursorTarget = element;
      previousCursor = element.style.cursor;
    }
    element.style.cursor = cursor;
  };
  const directionAt = (x, y) => {
    const root = document.documentElement;
    const width = root ? root.clientWidth : window.innerWidth;
    const height = root ? root.clientHeight : window.innerHeight;
    const left = x <= edge;
    const right = x >= width - edge;
    const top = includeTop && y <= edge;
    const bottom = includeBottom && y >= height - edge;
    if (top && left) return "north-west";
    if (top && right) return "north-east";
    if (bottom && left) return "south-west";
    if (bottom && right) return "south-east";
    if (top) return "north";
    if (bottom) return "south";
    if (left) return "west";
    if (right) return "east";
    return "";
  };
  const postResize = direction => {
    const message = JSON.stringify({ action: "resize-window", direction });
    if (window.ipc) {
      window.ipc.postMessage(message);
      return true;
    }
    if (window.chrome && window.chrome.webview) {
      window.chrome.webview.postMessage(message);
      return true;
    }
    return false;
  };
  window.addEventListener("pointermove", event => {
    if (event.buttons !== 0) return;
    setCursor(event.target, cursors[directionAt(event.clientX, event.clientY)] || "");
  }, true);
  window.addEventListener("pointerleave", resetCursor, true);
  window.addEventListener("pointerdown", event => {
    if (!event.isTrusted || event.button !== 0) return;
    const direction = directionAt(event.clientX, event.clientY);
    if (!direction || !postResize(direction)) return;
    event.preventDefault();
    event.stopImmediatePropagation();
  }, true);
})();
"#;

fn resize_handles_script(include_top: bool, include_bottom: bool) -> String {
    RESIZE_HANDLES_SCRIPT_TEMPLATE
        .replace(
            "__INCLUDE_TOP__",
            if include_top { "true" } else { "false" },
        )
        .replace(
            "__INCLUDE_BOTTOM__",
            if include_bottom { "true" } else { "false" },
        )
}

const WALLPAPER_LAYOUT_SCRIPT: &str = r#"
(() => {
  if (window.location.protocol !== "about:") return;
  let wallpaperSource = "";
  let wallpaperDimensions = null;
  let wallpaperRequestSource = null;
  let wallpaperFit = "cover";
  let layout = null;
  const root = () => document.documentElement;
  const setFallbackLayout = () => {
    root().style.setProperty("--wallpaper-size", wallpaperFit === "stretch" ? "100% 100%" : wallpaperFit);
    root().style.setProperty("--wallpaper-position", "center");
  };
  const updateLayout = () => {
    if (!wallpaperSource || !layout) {
      setFallbackLayout();
      return;
    }
    if (wallpaperDimensions) {
      const scale = wallpaperFit === "contain"
        ? Math.min(layout.width / wallpaperDimensions.width, layout.height / wallpaperDimensions.height)
        : Math.max(layout.width / wallpaperDimensions.width, layout.height / wallpaperDimensions.height);
      const width = wallpaperFit === "stretch" ? layout.width : wallpaperDimensions.width * scale;
      const height = wallpaperFit === "stretch" ? layout.height : wallpaperDimensions.height * scale;
      const left = (layout.width - width) / 2;
      const top = (layout.height - height) / 2;
      root().style.setProperty("--wallpaper-size", `${width}px ${height}px`);
      root().style.setProperty("--wallpaper-position", `${left}px ${top}px`);
      return;
    }
    if (wallpaperRequestSource === wallpaperSource) return;
    const requestedSource = wallpaperSource;
    wallpaperRequestSource = requestedSource;
    const image = new Image();
    image.onload = () => {
      if (wallpaperSource !== requestedSource) return;
      wallpaperRequestSource = null;
      if (image.naturalWidth && image.naturalHeight) {
        wallpaperDimensions = { width: image.naturalWidth, height: image.naturalHeight };
        updateLayout();
      } else {
        setFallbackLayout();
      }
    };
    image.onerror = () => {
      if (wallpaperSource !== requestedSource) return;
      wallpaperRequestSource = null;
      setFallbackLayout();
    };
    image.src = requestedSource;
  };
  window.ryoSetWallpaper = source => {
    const nextSource = typeof source === "string" ? source : "";
    if (nextSource !== wallpaperSource) {
      wallpaperSource = nextSource;
      wallpaperDimensions = null;
      wallpaperRequestSource = null;
    }
    root().style.setProperty("--wallpaper-image", wallpaperSource ? `url(${JSON.stringify(wallpaperSource)})` : "none");
    updateLayout();
  };
  window.ryoSetWallpaperOptions = (fit, blur) => {
    wallpaperFit = ["cover", "contain", "stretch"].includes(fit) ? fit : "cover";
    root().style.setProperty("--wallpaper-blur", `${blur}px`);
    updateLayout();
  };
  window.ryoSetWallpaperLayout = (width, height) => {
    layout = { width, height };
    updateLayout();
  };
})();
"#;

const TOOLBAR_HTML: &str = r#"<!doctype html>
<html lang="ru">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <style>
    * { box-sizing: border-box; }
    html, body { width: 100%; height: 100%; margin: 0; }
    :root { --accent: #315fc2; --wallpaper-image: none; --wallpaper-size: cover; --wallpaper-position: center; --wallpaper-blur: 0px; --wallpaper-overlay: rgba(247, 248, 252, .55); }
    body { --toolbar-bg: #f7f8fc; --surface: #fff; --text: #20232b; --muted: #687284; --border: #e2e4eb; --hover: #e8ebf3; background-color: var(--toolbar-bg); background-image: linear-gradient(var(--wallpaper-overlay), var(--wallpaper-overlay)), var(--wallpaper-image); background-size: var(--wallpaper-size); background-position: var(--wallpaper-position); background-attachment: fixed; background-repeat: no-repeat; color: var(--text); font: 14px "Segoe UI", sans-serif; }
    body[data-theme="dark"] { --toolbar-bg: #17191e; --surface: #252830; --text: #e8eaf0; --muted: #aab1c0; --border: #353943; --hover: #30343e; --wallpaper-overlay: rgba(23, 25, 30, .55); }
    .toolbar { height: 110px; padding: 0 0 4px; border-bottom: 1px solid var(--border); position: relative; isolation: isolate; }
    .toolbar::before { content: ""; position: absolute; z-index: 0; inset: 0; pointer-events: none; backdrop-filter: blur(var(--wallpaper-blur)); }
    .toolbar > * { position: relative; z-index: 1; }
    body.compact .toolbar { height: 94px; padding-bottom: 0; }
    .tabs-row { display: flex; align-items: flex-end; gap: 2px; height: 36px; padding-left: 8px; background: transparent; user-select: none; }
    body.compact .tabs-row { height: 32px; }
    .tabs { display: flex; flex: 0 1 auto; align-items: flex-end; gap: 2px; min-width: 0; max-width: calc(100% - 200px); height: 100%; overflow-x: auto; scrollbar-width: none; }
    .tabs::-webkit-scrollbar { display: none; }
    .tab { display: flex; flex: 1 1 240px; align-items: center; gap: 6px; min-width: 72px; max-width: 280px; height: 30px; padding: 0 8px 0 12px; border: 1px solid rgba(255, 255, 255, .24); border-radius: 999px; background: rgba(255, 255, 255, .14); backdrop-filter: blur(18px) saturate(145%); color: var(--muted); cursor: pointer; transition: background-color 150ms ease, border-color 150ms ease, color 150ms ease; }
    body[data-theme="dark"] .tab { border-color: rgba(255, 255, 255, .1); background: rgba(19, 21, 27, .25); }
    .tab.entering { animation: tab-enter 150ms ease-out both; }
    .tab.closing { min-width: 0; overflow: hidden; pointer-events: none; animation: tab-exit 140ms ease-in forwards; }
    @keyframes tab-enter { from { opacity: 0; flex-basis: 0; max-width: 0; gap: 0; padding-left: 0; padding-right: 0; transform: translateY(3px); } to { opacity: 1; flex-basis: 240px; max-width: 280px; gap: 6px; padding-left: 12px; padding-right: 8px; transform: translateY(0); } }
    @keyframes tab-exit { from { opacity: 1; flex-basis: 240px; max-width: 280px; gap: 6px; padding-left: 12px; padding-right: 8px; transform: translateY(0); } to { opacity: 0; flex-basis: 0; max-width: 0; gap: 0; padding-left: 0; padding-right: 0; transform: translateY(2px); } }
    @media (prefers-reduced-motion: reduce) { .tab.entering, .tab.closing { animation-duration: 1ms; } }
    body.compact .tab { height: 27px; }
    .tab:hover { color: var(--text); }
    .tab.active { border-color: color-mix(in srgb, var(--accent) 44%, transparent); background: rgba(255, 255, 255, .36); box-shadow: 0 3px 12px rgba(20, 25, 35, .1); color: var(--text); }
    body[data-theme="dark"] .tab.active { background: rgba(34, 37, 45, .58); box-shadow: 0 3px 14px rgba(0, 0, 0, .2); }
    .tab-favicon { display: grid; flex: none; place-items: center; width: 18px; height: 18px; overflow: hidden; border-radius: 5px; background: color-mix(in srgb, var(--accent) 14%, transparent); color: var(--accent); font-size: 10px; font-weight: 700; }
    .tab-favicon.has-image { background: transparent; }
    .tab-favicon img { width: 100%; height: 100%; object-fit: contain; }
    .tab-title { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12px; }
    .tab-close { flex: none; width: 22px; height: 22px; border-radius: 6px; font-size: 14px; opacity: 0; }
    .tab:hover .tab-close, .tab.active .tab-close, .tab:focus-within .tab-close { opacity: 1; }
    .tab-close:hover { background: var(--hover); color: var(--text); }
    .new-tab { flex: none; width: 30px; height: 30px; margin-bottom: 1px; border-radius: 50%; background: rgba(255, 255, 255, .16); backdrop-filter: blur(16px); font-size: 20px; }
    body.compact .new-tab { height: 27px; }
    .drag-region { flex: 1; align-self: stretch; min-width: 12px; cursor: default; }
    .window-controls { display: flex; flex: none; align-self: flex-start; height: 32px; }
    .window-controls button { width: 46px; height: 32px; border-radius: 0; color: var(--text); font-size: 14px; }
    .window-controls button:hover { background: var(--hover); color: var(--text); }
    .window-controls #close-window:hover { background: #c42b1c; color: #fff; }
    body.compact .row { height: 38px; }
    body.compact .status { height: 24px; }
    .row { display: flex; align-items: center; gap: 8px; height: 43px; }
    button { width: 34px; height: 34px; border: 0; border-radius: 9px; background: transparent; color: var(--muted); font-size: 17px; cursor: pointer; }
    button:not(.primary):hover { background: color-mix(in srgb, var(--accent) 10%, transparent); color: var(--accent); }
    button:focus-visible, input:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
    button.primary { width: auto; padding: 0 15px; background: var(--accent); color: white; font-size: 13px; font-weight: 600; }
    button.primary:hover { filter: brightness(.9); }
    .address { display: flex; align-items: center; flex: 1; height: 36px; padding: 0 11px; border: 1px solid var(--border); border-radius: 10px; background: var(--surface); }
    .address:focus-within { border-color: var(--accent); box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 12%, transparent); }
    .address input:focus-visible { outline: 0; }
    #security { margin-right: 9px; color: #687284; }
    #security.secure { color: #32845a; }
    input { width: 100%; border: 0; outline: 0; background: transparent; color: var(--text); font: inherit; }
    .status { display: flex; align-items: center; gap: 10px; height: 27px; padding-left: 90px; color: #777f8d; font-size: 12px; }
    #page-title { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    #find-panel { display: none; position: absolute; z-index: 5; top: 76px; right: 18px; width: 330px; padding: 8px; border: 1px solid var(--border); border-radius: 10px; background: var(--surface); box-shadow: 0 8px 28px #18223a24; }
    #find-panel.open { display: flex; gap: 5px; }
    #find-input { min-width: 0; height: 30px; padding: 0 8px; border: 1px solid var(--border); border-radius: 6px; background: var(--surface); color: var(--text); }
    #find-input:focus { border-color: var(--accent); box-shadow: 0 0 0 2px color-mix(in srgb, var(--accent) 16%, transparent); outline: 0; }
    #find-panel button { flex: none; width: 30px; height: 30px; }
  </style>
</head>
<body>
  <div class="toolbar">
    <div class="tabs-row">
      <div class="tabs" id="tabs" role="tablist" aria-label="Вкладки"></div>
      <button class="new-tab" id="new-tab" title="Новая вкладка (Ctrl+T)" aria-label="Новая вкладка">+</button>
      <div class="drag-region" id="drag-region" aria-hidden="true"></div>
      <div class="window-controls" aria-label="Управление окном">
        <button id="minimize-window" title="Свернуть" aria-label="Свернуть">−</button>
        <button id="maximize-window" title="Развернуть" aria-label="Развернуть">□</button>
        <button id="close-window" title="Закрыть окно" aria-label="Закрыть окно">×</button>
      </div>
    </div>
    <div class="row">
      <button id="back" title="Назад" aria-label="Назад">←</button>
      <button id="forward" title="Вперёд" aria-label="Вперёд">→</button>
      <button id="home" title="Домой" aria-label="Домой">⌂</button>
      <button id="reload" title="Обновить" aria-label="Обновить">↻</button>
      <button id="settings" title="Настройки браузера" aria-label="Настройки браузера">⚙</button>
      <div class="address">
        <span id="security">●</span>
        <input id="address-input" type="text" autocomplete="url" spellcheck="false"
               placeholder="Введите адрес сайта или поисковый запрос">
      </div>
      <button class="primary" id="go">Перейти</button>
    </div>
    <div class="status"><span id="status">Готово</span><span id="page-title"></span></div>
    <div id="find-panel">
      <input id="find-input" type="text" placeholder="Найти на странице" aria-label="Найти на странице">
      <button id="find-prev" title="Предыдущее совпадение">↑</button>
      <button id="find-next" title="Следующее совпадение">↓</button>
      <button id="find-close" title="Закрыть">×</button>
    </div>
  </div>
  <script>
    (() => {
      const address = document.getElementById("address-input");
      const send = (action, url) => window.ipc.postMessage(JSON.stringify({ action, url }));
      const maximizeButton = document.getElementById("maximize-window");
      const dragRegion = document.getElementById("drag-region");
      document.getElementById("back").onclick = () => send("back");
      document.getElementById("forward").onclick = () => send("forward");
      document.getElementById("home").onclick = () => send("home");
      document.getElementById("reload").onclick = () => send("reload");
      document.getElementById("go").onclick = () => send("navigate", address.value);
      document.getElementById("new-tab").onclick = () => send("new-tab");
      document.getElementById("minimize-window").onclick = () => send("minimize-window");
      maximizeButton.onclick = () => send("toggle-maximize");
      document.getElementById("close-window").onclick = () => send("close-window");
      dragRegion.addEventListener("mousedown", event => {
        if (event.button === 0) {
          event.preventDefault();
          send("drag-window");
        }
      });
      dragRegion.addEventListener("dblclick", event => {
        event.preventDefault();
        send("toggle-maximize");
      });
      document.getElementById("settings").onclick = () => send("settings");
      const findPanel = document.getElementById("find-panel");
      const findInput = document.getElementById("find-input");
      const sendFind = direction => send("find", JSON.stringify({ text: findInput.value, direction }));
      window.ryoFindMove = previous => sendFind(previous ? "previous" : "next");
      document.getElementById("find-prev").onclick = () => sendFind("previous");
      document.getElementById("find-next").onclick = () => sendFind("next");
      document.getElementById("find-close").onclick = () => { findPanel.classList.remove("open"); address.focus(); };
      findInput.addEventListener("input", () => sendFind("next"));
      findInput.addEventListener("keydown", event => {
        if (event.key === "Enter") sendFind(event.shiftKey ? "previous" : "next");
        if (event.key === "Escape") { findPanel.classList.remove("open"); address.focus(); }
      });
      address.addEventListener("keydown", event => {
        if (event.key === "Enter") send("navigate", address.value);
        if (event.key === "Escape") address.blur();
      });
      document.addEventListener("keydown", event => {
        const key = event.key.toLowerCase();
        let action = null;
        if ((event.ctrlKey || event.metaKey) && key === "t") action = event.shiftKey ? "reopen-tab" : "new-tab";
        else if ((event.ctrlKey || event.metaKey) && key === "w") action = event.shiftKey ? "close-window" : "close-tab";
        else if ((event.ctrlKey || event.metaKey) && key === "l") action = "focus-address";
        else if ((event.ctrlKey || event.metaKey) && key === "r") action = "reload";
        else if ((event.ctrlKey || event.metaKey) && key === "f") action = "find";
        else if ((event.ctrlKey || event.metaKey) && key === "g") action = event.shiftKey ? "find-previous" : "find-next";
        else if ((event.ctrlKey || event.metaKey) && key === "tab") action = event.shiftKey ? "previous-tab" : "next-tab";
        else if ((event.ctrlKey || event.metaKey) && /^[1-9]$/.test(key)) action = "select-tab:" + key;
        else if (event.altKey && key === "arrowleft") action = "back";
        else if (event.altKey && key === "arrowright") action = "forward";
        else if (event.altKey && key === "home") action = "home";
        else if ((event.ctrlKey || event.metaKey) && key === "pageup") action = "previous-tab";
        else if ((event.ctrlKey || event.metaKey) && key === "pagedown") action = "next-tab";
        else if (key === "f6") action = "focus-address";
        else if (key === "f11") action = "fullscreen";
        else if ((event.ctrlKey || event.metaKey) && key === "p") action = "print";
        else if (key === "f12" || ((event.ctrlKey || event.metaKey) && event.shiftKey && key === "i")) action = "devtools";
        else if ((event.ctrlKey || event.metaKey) && (key === "+" || key === "=")) action = "zoom-in";
        else if ((event.ctrlKey || event.metaKey) && key === "-") action = "zoom-out";
        else if ((event.ctrlKey || event.metaKey) && key === "0") action = "zoom-reset";
        else if ((event.ctrlKey || event.metaKey) && key === ",") action = "settings";
        else if (key === "f5") action = event.ctrlKey ? "reload" : "reload";
        if (!action) return;
        event.preventDefault();
        event.stopImmediatePropagation();
        send("hotkey:" + action);
      }, true);
      window.ryoFocusAddress = () => { address.focus(); address.select(); };
      window.ryoOpenFind = () => { findPanel.classList.add("open"); findInput.focus(); findInput.select(); };
      window.ryoSetMaximized = maximized => {
        maximizeButton.textContent = maximized ? "▢" : "□";
        maximizeButton.title = maximized ? "Восстановить" : "Развернуть";
        maximizeButton.setAttribute("aria-label", maximizeButton.title);
      };
      const getTabFallback = url => {
        try { return new URL(url).hostname[0].toUpperCase(); } catch { return "R"; }
      };
      const createTabElement = tab => {
        const item = document.createElement("div");
        item.className = "tab entering";
        item.dataset.tabId = String(tab.id);
        item.setAttribute("role", "tab");
        item.onclick = event => {
          if (!event.target.closest(".tab-close")) send("select-tab:" + tab.id);
        };
        const favicon = document.createElement("span");
        favicon.className = "tab-favicon";
        const title = document.createElement("span");
        title.className = "tab-title";
        const close = document.createElement("button");
        close.className = "tab-close";
        close.type = "button";
        close.textContent = "×";
        close.title = "Закрыть вкладку";
        close.onclick = event => {
          event.stopPropagation();
          send("close-tab:" + tab.id);
        };
        item.append(favicon, title, close);
        item.addEventListener("animationend", event => {
          if (event.animationName === "tab-enter") item.classList.remove("entering");
        });
        return item;
      };
      const updateTabElement = (item, tab, activeId) => {
        const title = tab.title || tab.url || "Новая вкладка";
        item.classList.remove("closing");
        item.classList.toggle("active", tab.id === activeId);
        item.setAttribute("aria-selected", String(tab.id === activeId));
        item.title = tab.url || "Новая вкладка";
        item.querySelector(".tab-title").textContent = title;
        const close = item.querySelector(".tab-close");
        close.setAttribute("aria-label", `Закрыть вкладку ${title}`);

        const faviconUrl = tab.favicon_url || "";
        if (item.dataset.faviconUrl !== faviconUrl) {
          item.dataset.faviconUrl = faviconUrl;
          const favicon = item.querySelector(".tab-favicon");
          favicon.classList.remove("has-image");
          favicon.replaceChildren();
          favicon.textContent = getTabFallback(tab.url);
          if (faviconUrl) {
            const image = new Image();
            image.alt = "";
            image.onload = () => {
              if (item.dataset.faviconUrl !== faviconUrl) return;
              favicon.textContent = "";
              favicon.classList.add("has-image");
              favicon.appendChild(image);
            };
            image.src = faviconUrl;
          }
        } else if (!faviconUrl) {
          item.querySelector(".tab-favicon").textContent = getTabFallback(tab.url);
        }
      };
      window.ryoSetTabs = (tabs, activeId) => {
        const strip = document.getElementById("tabs");
        const existing = new Map(
          [...strip.querySelectorAll(".tab")].map(item => [Number(item.dataset.tabId), item])
        );
        const activeIds = new Set(tabs.map(tab => tab.id));
        for (const [id, item] of existing) {
          if (activeIds.has(id) || item.classList.contains("closing")) continue;
          item.classList.remove("entering");
          item.classList.add("closing");
          const finishClose = event => {
            if (event.animationName !== "tab-exit") return;
            item.removeEventListener("animationend", finishClose);
            if (item.classList.contains("closing")) item.remove();
          };
          item.addEventListener("animationend", finishClose);
        }
        tabs.forEach(tab => {
          let item = existing.get(tab.id);
          if (!item) item = createTabElement(tab);
          updateTabElement(item, tab, activeId);
          strip.appendChild(item);
          if (tab.id === activeId) item.scrollIntoView({ block: "nearest", inline: "nearest" });
        });
      };
      window.ryoSetAddress = value => {
        address.value = value;
        const security = document.getElementById("security");
        const secure = value.startsWith("https://");
        security.textContent = secure ? "●" : "ⓘ";
        security.style.visibility = value ? "visible" : "hidden";
        security.classList.toggle("secure", secure);
      };
      window.ryoSetStatus = value => {
        document.getElementById("status").textContent = value;
      };
      window.ryoSetTitle = value => {
        document.getElementById("page-title").textContent = value;
      };
      window.ryoApplySettings = settings => {
        document.body.dataset.theme = settings.theme === "system"
          ? (matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light")
          : settings.theme;
        document.body.classList.toggle("compact", settings.compact_mode);
        document.documentElement.style.setProperty("--accent", settings.accent);
        window.ryoSetWallpaper(settings.wallpaper);
        window.ryoSetWallpaperOptions(settings.wallpaper_fit, settings.wallpaper_blur);
        document.getElementById("home").style.display = settings.show_home_button ? "" : "none";
        document.getElementById("page-title").style.display = settings.show_page_title ? "" : "none";
      };
      send("ready");
    })();
  </script>
</body>
</html>"#;

const HOME_PAGE_HTML: &str = r#"<!doctype html>
<html lang="ru">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Ryo</title>
  <style>
    * { box-sizing: border-box; }
    html, body { min-height: 100%; margin: 0; }
    :root { --accent: #315fc2; --wallpaper-image: none; --wallpaper-size: cover; --wallpaper-position: center; --wallpaper-overlay: rgba(247, 248, 252, .55); }
    body {
      --bg: #f7f8fc;
      --surface: #fff;
      --text: #20232b;
      --muted: #8b94a4;
      display: flex;
      justify-content: center;
      background-color: var(--bg);
      background-image: linear-gradient(var(--wallpaper-overlay), var(--wallpaper-overlay)), var(--wallpaper-image);
      background-size: var(--wallpaper-size);
      background-position: var(--wallpaper-position);
      background-attachment: fixed;
      background-repeat: no-repeat;
      color: var(--text);
      font: 15px "Segoe UI", sans-serif;
    }
    body[data-theme="dark"] { --bg: #17191e; --surface: #22252c; --text: #e8eaf0; --muted: #aab1c0; --wallpaper-overlay: rgba(23, 25, 30, .55); }
    main { width: min(760px, calc(100% - 40px)); padding-top: clamp(75px, 15vh, 150px); }
    .brand { display: flex; align-items: center; justify-content: center; gap: 16px; margin-bottom: 34px; }
    .mark {
      display: grid;
      place-items: center;
      width: 62px;
      height: 62px;
      border-radius: 20px;
      background: var(--accent);
      box-shadow: 0 10px 26px color-mix(in srgb, var(--accent) 20%, transparent);
      color: white;
      font-size: 34px;
      font-weight: 700;
    }
    h1 { margin: 0; color: var(--text); font-size: 48px; font-weight: 650; letter-spacing: -2px; }
    .search {
      display: flex;
      align-items: center;
      gap: 12px;
      height: 58px;
      padding: 0 9px 0 20px;
      border: 1px solid #e2e6ef;
      border-radius: 18px;
      background: var(--surface);
      box-shadow: 0 8px 28px #24365c0c;
    }
    .search:focus-within { border-color: var(--accent); box-shadow: 0 0 0 4px color-mix(in srgb, var(--accent) 14%, transparent), 0 8px 28px #24365c0c; }
    .search-icon { color: #73809a; font-size: 22px; }
    input {
      flex: 1;
      min-width: 0;
      height: 100%;
      border: 0;
      outline: 0;
      background: transparent;
      color: var(--text);
      font: inherit;
      font-size: 16px;
    }
    input::placeholder { color: #9aa2b1; }
    .search button {
      width: 42px;
      height: 42px;
      border: 0;
      border-radius: 13px;
      background: var(--accent);
      color: white;
      font-size: 20px;
      cursor: pointer;
    }
    .search button:hover { filter: brightness(.9); }
    .bookmarks { margin-top: 62px; }
    .bookmarks h2, .activity h2 { margin: 0 0 16px; color: var(--text); font-size: 16px; font-weight: 600; }
    .empty {
      display: grid;
      place-items: center;
      min-height: 150px;
      border: 1px dashed #d8deea;
      border-radius: 18px;
      color: var(--muted);
      text-align: center;
    }
    .empty span { display: block; margin-bottom: 8px; color: #aab2c0; font-size: 25px; }
    .activity { display: none; margin-top: 30px; }
    .activity.visible { display: block; }
    .activity h2 { margin: 0 0 12px; color: var(--accent); font-size: 15px; font-weight: 600; }
    .activity-items { display: flex; flex-wrap: wrap; gap: 9px; }
    .activity-items a {
      max-width: 100%;
      overflow: hidden;
      padding: 9px 13px;
      border: 1px solid #e2e6ef;
      border-radius: 11px;
      background: var(--surface);
      color: var(--text);
      text-decoration: none;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    .activity-items a.website-link { display: flex; align-items: center; gap: 9px; }
    .activity-items a.website-link > span:last-child { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; }
    .site-favicon { display: grid; flex: none; place-items: center; width: 22px; height: 22px; overflow: hidden; border-radius: 6px; background: color-mix(in srgb, var(--accent) 14%, transparent); color: var(--accent); font-size: 11px; font-weight: 700; }
    .site-favicon.has-image { background: transparent; }
    .site-favicon img { width: 100%; height: 100%; object-fit: contain; }
    .activity-items a:hover { border-color: var(--accent); color: var(--accent); background: color-mix(in srgb, var(--accent) 5%, var(--surface)); }
    @media (max-height: 650px) {
      main { padding-top: 48px; }
      .bookmarks { margin-top: 38px; }
      .empty { min-height: 110px; }
    }
  </style>
</head>
<body>
  <main>
    <div class="brand"><div class="mark">R</div><h1>Ryo</h1></div>
    <form class="search" action="https://www.google.com/search" method="get" role="search">
      <span class="search-icon" aria-hidden="true">⌕</span>
      <input type="search" name="q" placeholder="Поиск в интернете" aria-label="Поиск в интернете" autofocus>
      <button type="submit" aria-label="Искать">→</button>
    </form>
    <section class="bookmarks" aria-label="Закладки">
      <h2>Закладки</h2>
      <div class="empty"><div><span>◇</span>Место для ваших закладок</div></div>
    </section>
    <section class="activity" id="recent-searches"><h2>Недавние запросы</h2><div class="activity-items"></div></section>
    <section class="activity" id="recent-pages"><h2>Недавно открывали</h2><div class="activity-items"></div></section>
  </main>
  <script>
    window.ryoApplySettings = settings => {
      document.body.dataset.theme = settings.theme === "system"
        ? (matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light")
        : settings.theme;
      document.documentElement.style.setProperty("--accent", settings.accent);
      window.ryoSetWallpaper(settings.wallpaper);
      window.ryoSetWallpaperOptions(settings.wallpaper_fit, settings.wallpaper_blur);
      document.querySelector(".bookmarks").style.display = settings.show_bookmarks ? "" : "none";
      document.getElementById("recent-searches").style.display = settings.show_recent_searches ? "" : "none";
      document.getElementById("recent-pages").style.display = settings.show_recent_sites ? "" : "none";
      const searchUrls = {
        google: "https://www.google.com/search",
        bing: "https://www.bing.com/search",
        duckduckgo: "https://duckduckgo.com/",
        brave: "https://search.brave.com/search"
      };
      document.querySelector(".search").action = searchUrls[settings.search_engine] || searchUrls.google;
    };
    window.ryoSetActivity = (searches, visits) => {
      const render = (id, entries, makeLink) => {
        const section = document.getElementById(id);
        const list = section.querySelector(".activity-items");
        list.replaceChildren();
        entries.forEach(entry => list.appendChild(makeLink(entry)));
        section.classList.toggle("visible", entries.length > 0);
      };
      render("recent-searches", searches, query => {
        const link = document.createElement("a");
        const searchUrl = new URL(document.querySelector(".search").action);
        searchUrl.searchParams.set("q", query);
        link.href = searchUrl.toString();
        link.textContent = query;
        return link;
      });
      render("recent-pages", visits, visit => {
        const link = document.createElement("a");
        link.className = "website-link";
        link.href = visit.url;
        link.title = visit.url;
        const icon = document.createElement("span");
        icon.className = "site-favicon";
        let hostname = "";
        try { hostname = new URL(visit.url).hostname; } catch {}
        icon.textContent = hostname ? hostname[0].toUpperCase() : "R";
        if (visit.favicon_url) {
          const image = new Image();
          image.alt = "";
          image.onload = () => {
            icon.textContent = "";
            icon.classList.add("has-image");
            icon.appendChild(image);
          };
          image.src = visit.favicon_url;
        }
        const title = document.createElement("span");
        title.textContent = visit.title || visit.url;
        link.append(icon, title);
        return link;
      });
    };
  </script>
</body>
</html>"#;

const SETTINGS_PAGE_HTML: &str = r##"<!doctype html>
<html lang="ru">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Настройки Ryo</title>
  <style>
    * { box-sizing: border-box; }
    :root { --accent: #315fc2; --wallpaper-image: none; --wallpaper-size: cover; --wallpaper-position: center; --wallpaper-overlay: rgba(247, 248, 252, .55); }
    body {
      --bg: #f7f8fc;
      --card: #fff;
      --text: #252a35;
      --muted: #6e7788;
      --border: #e2e6ef;
      margin: 0;
      background-color: var(--bg);
      background-image: linear-gradient(var(--wallpaper-overlay), var(--wallpaper-overlay)), var(--wallpaper-image);
      background-size: var(--wallpaper-size);
      background-position: var(--wallpaper-position);
      background-attachment: fixed;
      background-repeat: no-repeat;
      color: var(--text);
      font: 14px "Segoe UI", sans-serif;
    }
    body[data-theme="dark"] { --bg: #17191e; --card: #22252c; --text: #e8eaf0; --muted: #aab1c0; --border: #353943; --wallpaper-overlay: rgba(23, 25, 30, .55); }
    main { width: min(900px, calc(100% - 40px)); margin: 0 auto; padding: 34px 0 60px; }
    h1 { margin: 0 0 6px; font-size: 30px; letter-spacing: -.5px; }
    .intro { margin: 0 0 26px; color: var(--muted); }
    section { margin: 18px 0; padding: 22px 24px; border: 1px solid var(--border); border-radius: 16px; background: var(--card); }
    h2 { margin: 0 0 16px; color: var(--accent); font-size: 17px; }
    .field { display: flex; align-items: center; justify-content: space-between; gap: 24px; min-height: 48px; border-top: 1px solid var(--border); }
    .field:first-of-type { border-top: 0; }
    .description { color: var(--muted); font-size: 12px; }
    select { min-width: 190px; padding: 9px 11px; border: 1px solid var(--border); border-radius: 9px; background: var(--card); color: var(--text); font: inherit; }
    .wallpaper-url { width: min(420px, 55%); min-width: 0; padding: 9px 11px; border: 1px solid var(--border); border-radius: 9px; background: var(--card); color: var(--text); font: inherit; }
    .wallpaper-file { width: min(420px, 55%); min-width: 0; color: var(--muted); font: inherit; }
    .wallpaper-file::file-selector-button { padding: 9px 12px; border: 1px solid var(--border); border-radius: 9px; background: var(--card); color: var(--text); cursor: pointer; }
    .wallpaper-file::file-selector-button:hover { border-color: var(--accent); color: var(--accent); }
    .range-field { display: flex; align-items: center; gap: 12px; min-width: min(420px, 55%); }
    .range-field input[type=range] { flex: 1; min-width: 120px; accent-color: var(--accent); }
    .range-field output { min-width: 52px; color: var(--muted); text-align: right; }
    .wallpaper-file-row { padding-top: 8px; }
    #wallpaper-file-name, #wallpaper-status { color: var(--muted); font-size: 12px; }
    #wallpaper-status { color: var(--accent); }
    select:focus-visible, button:focus-visible { border-color: var(--accent); outline: 2px solid color-mix(in srgb, var(--accent) 35%, transparent); outline-offset: 2px; }
    button:not(.primary):not(.danger):hover { border-color: var(--accent); color: var(--accent); }
    input[type=checkbox] { width: 18px; height: 18px; accent-color: var(--accent); }
    .switch { display: flex; align-items: center; gap: 10px; }
    .actions { display: flex; align-items: center; gap: 12px; margin-top: 24px; }
    button { padding: 10px 15px; border: 1px solid var(--border); border-radius: 9px; background: var(--card); color: var(--text); font: inherit; cursor: pointer; }
    button.primary { border-color: var(--accent); background: var(--accent); color: white; font-weight: 600; }
    button.primary:hover { filter: brightness(.9); }
    button.danger { color: #b33d4b; }
    #save-status { color: var(--accent); }
    @media (max-width: 580px) {
      .field { align-items: flex-start; flex-direction: column; justify-content: center; gap: 8px; padding: 12px 0; }
      select { width: 100%; }
      .wallpaper-url, .wallpaper-file { width: 100%; }
      .actions { align-items: flex-start; flex-direction: column; }
    }
  </style>
</head>
<body>
  <main>
    <h1>Настройки</h1>
    <p class="intro">Настройте внешний вид и поведение Ryo. Изменения применяются автоматически.</p>
    <form id="settings-form">
      <section>
        <h2>Внешний вид</h2>
        <label class="field"><span>Тема</span><select name="theme"><option value="system">Как в системе</option><option value="light">Светлая</option><option value="dark">Тёмная</option></select></label>
        <label class="field"><span>Цвет акцента</span><select name="accent"><option value="#315fc2">Синий</option><option value="#7456c7">Фиолетовый</option><option value="#27815a">Зелёный</option><option value="#ca6c2f">Оранжевый</option><option value="#c34f5e">Красный</option></select></label>
        <label class="field"><span>Плотность панели</span><span class="switch"><input name="compact_mode" type="checkbox"> Компактная</span></label>
        <label class="field"><span>Масштаб страниц</span><select name="default_zoom"><option value="75">75%</option><option value="90">90%</option><option value="100">100%</option><option value="110">110%</option><option value="125">125%</option><option value="150">150%</option></select></label>
        <label class="field"><span>Кнопка «Домой»</span><span class="switch"><input name="show_home_button" type="checkbox"> Показывать</span></label>
        <label class="field"><span>Название страницы в панели</span><span class="switch"><input name="show_page_title" type="checkbox"> Показывать</span></label>
      </section>
      <section>
        <h2>Обои браузера</h2>
        <p class="description">Фон применяется к панели и встроенным страницам, но не к открытым сайтам.</p>
        <label class="field"><span>Ссылка на изображение</span><input class="wallpaper-url" id="wallpaper-url" type="url" placeholder="https://example.com/wallpaper.jpg"></label>
        <label class="field"><span>Локальное изображение</span><input class="wallpaper-file" id="wallpaper-file" type="file" accept="image/*,.gif,.webp,.avif,.bmp,.tif,.tiff,.heic"></label>
        <div class="wallpaper-file-row"><span id="wallpaper-file-name">Файл не выбран</span></div>
        <input type="hidden" name="wallpaper">
        <label class="field"><span>Масштабирование обоев</span><select name="wallpaper_fit"><option value="cover">Заполнить окно (обрезать края)</option><option value="contain">Вместить изображение целиком</option><option value="stretch">Растянуть на окно</option></select></label>
        <label class="field"><span>Размытие верхней панели</span><span class="range-field"><input name="wallpaper_blur" type="range" min="0" max="24" step="1"><output id="wallpaper-blur-value">0 px</output></span></label>
        <div class="actions">
          <button id="clear-wallpaper" type="button">Убрать обои</button>
          <span id="wallpaper-status" role="status"></span>
        </div>
        <p class="description">Изменения применяются сразу. GIF-анимация сохраняется.</p>
      </section>
      <section>
        <h2>Запуск и поиск</h2>
        <label class="field"><span>При запуске восстановить вкладки</span><span class="switch"><input name="restore_session" type="checkbox"> Включено</span></label>
        <label class="field"><span>Поисковая система</span><select name="search_engine"><option value="google">Google</option><option value="bing">Bing</option><option value="duckduckgo">DuckDuckGo</option><option value="brave">Brave Search</option></select></label>
        <label class="field"><span>Открывать всплывающие ссылки в новых вкладках</span><span class="switch"><input name="open_popups_in_tabs" type="checkbox"> Включено</span></label>
      </section>
      <section>
        <h2>Домашняя страница</h2>
        <label class="field"><span>Область закладок</span><span class="switch"><input name="show_bookmarks" type="checkbox"> Показывать</span></label>
        <label class="field"><span>Недавние поисковые запросы</span><span class="switch"><input name="show_recent_searches" type="checkbox"> Показывать</span></label>
        <label class="field"><span>Недавно открытые сайты</span><span class="switch"><input name="show_recent_sites" type="checkbox"> Показывать</span></label>
      </section>
      <section>
        <h2>Конфиденциальность и сайты</h2>
        <label class="field"><span>Сохранять историю посещений</span><span class="switch"><input name="save_history" type="checkbox"> Включено</span></label>
        <label class="field"><span>Сохранять историю поисковых запросов</span><span class="switch"><input name="save_searches" type="checkbox"> Включено</span></label>
        <label class="field"><span>Автовоспроизведение в новых вкладках</span><span class="switch"><input name="allow_autoplay" type="checkbox"> Включено</span></label>
        <div class="actions"><button id="clear-history" class="danger" type="button">Очистить историю и запросы</button></div>
      </section>
      <div class="actions">
        <button id="reset-settings" type="button">Сбросить настройки</button>
        <span id="save-status" role="status"></span>
      </div>
    </form>
  </main>
  <script>
    (() => {
      const form = document.getElementById("settings-form");
      const wallpaperValue = form.elements.namedItem("wallpaper");
      const wallpaperUrl = document.getElementById("wallpaper-url");
      const wallpaperFile = document.getElementById("wallpaper-file");
      const wallpaperFileName = document.getElementById("wallpaper-file-name");
      const wallpaperStatus = document.getElementById("wallpaper-status");
      let wallpaperReader = null;
      let wallpaperCheckImage = null;
      let wallpaperUrlTimer = null;
      let settingsSaveTimer = null;
      const send = data => {
        const message = JSON.stringify(data);
        const status = document.getElementById("save-status");
        try {
          if (window.chrome && window.chrome.webview) {
            window.chrome.webview.postMessage(message);
          } else if (window.ipc) {
            window.ipc.postMessage(message);
          } else {
            status.textContent = "Связь с браузером недоступна";
            return;
          }
          status.textContent = "Применение…";
        } catch (error) {
          status.textContent = `Ошибка связи: ${error.message}`;
        }
      };
      const readSettings = () => {
        const result = {};
        for (const input of form.elements) {
          if (!input.name) continue;
          result[input.name] = input.type === "checkbox" ? input.checked : input.value;
        }
        result.default_zoom = Number(result.default_zoom);
        result.wallpaper_blur = Number(result.wallpaper_blur);
        return result;
      };
      const scheduleSettingsSave = (delay = 180) => {
        clearTimeout(settingsSaveTimer);
        settingsSaveTimer = setTimeout(() => {
          settingsSaveTimer = null;
          send({ action: "save", settings: readSettings() });
        }, delay);
      };
      const cancelWallpaperCheck = () => {
        clearTimeout(wallpaperUrlTimer);
        wallpaperUrlTimer = null;
        wallpaperCheckImage = null;
      };
      const updateBlurValue = () => {
        document.getElementById("wallpaper-blur-value").value =
          `${form.elements.namedItem("wallpaper_blur").value} px`;
      };
      window.ryoSetSettings = settings => {
        const preserveWallpaperDraft =
          document.activeElement === wallpaperUrl ||
          Boolean(wallpaperReader || wallpaperCheckImage || wallpaperUrlTimer);
        Object.entries(settings).forEach(([name, value]) => {
          const input = form.elements.namedItem(name);
          if (!input) return;
          if (input.type === "checkbox") input.checked = Boolean(value);
          else input.value = String(value);
        });
        const wallpaper = String(settings.wallpaper || "");
        wallpaperValue.value = wallpaper;
        if (!preserveWallpaperDraft) {
          wallpaperUrl.value = wallpaper.startsWith("data:image/") ? "" : wallpaper;
          wallpaperFileName.textContent = wallpaper.startsWith("data:image/")
            ? "Локальные обои сохранены"
            : "Файл не выбран";
        }
        window.ryoSetWallpaper(wallpaper);
        window.ryoSetWallpaperOptions(settings.wallpaper_fit, settings.wallpaper_blur);
        document.body.dataset.theme = settings.theme === "system"
          ? (matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light")
          : settings.theme;
        document.documentElement.style.setProperty("--accent", settings.accent);
        updateBlurValue();
      };
      const validateWallpaper = (source, fileName = "") => {
        const image = new Image();
        wallpaperCheckImage = image;
        wallpaperStatus.textContent = "Проверка изображения…";
        image.onload = () => {
          if (wallpaperCheckImage !== image) return;
          wallpaperCheckImage = null;
          wallpaperValue.value = source;
          wallpaperUrl.value = source.startsWith("data:image/") ? "" : source;
          wallpaperFileName.textContent = fileName || "Файл не выбран";
          wallpaperStatus.textContent = "";
          scheduleSettingsSave(0);
        };
        image.onerror = () => {
          if (wallpaperCheckImage !== image) return;
          wallpaperCheckImage = null;
          wallpaperFileName.textContent = fileName || "Файл не выбран";
          wallpaperStatus.textContent = "Браузер не смог загрузить это изображение";
        };
        image.src = source;
      };
      const validateWallpaperUrl = source => {
        let url;
        try {
          url = new URL(source);
        } catch {
          wallpaperStatus.textContent = "Укажите корректную ссылку на изображение";
          return;
        }
        if (!["http:", "https:"].includes(url.protocol) || url.username || url.password) {
          wallpaperStatus.textContent = "Разрешены только ссылки HTTP(S) без учётных данных";
          return;
        }
        validateWallpaper(source);
      };
      wallpaperUrl.addEventListener("input", () => {
        if (wallpaperReader && wallpaperReader.readyState === FileReader.LOADING) wallpaperReader.abort();
        wallpaperReader = null;
        cancelWallpaperCheck();
        wallpaperFile.value = "";
        wallpaperFileName.textContent = "Файл не выбран";
        wallpaperStatus.textContent = "";
        const source = wallpaperUrl.value.trim();
        if (!source) {
          wallpaperValue.value = "";
          scheduleSettingsSave(0);
          return;
        }
        wallpaperUrlTimer = setTimeout(() => {
          wallpaperUrlTimer = null;
          if (wallpaperUrl.value.trim() === source) validateWallpaperUrl(source);
        }, 350);
      });
      wallpaperFile.addEventListener("change", () => {
        if (wallpaperReader && wallpaperReader.readyState === FileReader.LOADING) wallpaperReader.abort();
        wallpaperReader = null;
        cancelWallpaperCheck();
        const file = wallpaperFile.files && wallpaperFile.files[0];
        if (!file) return;
        const mimeByExtension = {
          png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg",
          gif: "image/gif", webp: "image/webp", avif: "image/avif",
          bmp: "image/bmp", tif: "image/tiff", tiff: "image/tiff",
          heic: "image/heic", heif: "image/heif"
        };
        const reportedMime = file.type.toLowerCase().split(";")[0];
        const extension = file.name.split(".").pop().toLowerCase();
        const mime = reportedMime.startsWith("image/")
          ? reportedMime
          : mimeByExtension[extension];
        if (!mime || mime === "image/svg+xml") {
          wallpaperFile.value = "";
          wallpaperStatus.textContent = "Выберите растровое изображение";
          return;
        }
        const reader = new FileReader();
        wallpaperReader = reader;
        wallpaperFileName.textContent = "Чтение файла…";
        reader.onload = () => {
          if (wallpaperReader !== reader) return;
          wallpaperReader = null;
          if (typeof reader.result !== "string") {
            wallpaperFileName.textContent = "Файл не выбран";
            wallpaperStatus.textContent = "Не удалось прочитать изображение";
            return;
          }
          const comma = reader.result.indexOf(",");
          if (comma < 0) {
            wallpaperFileName.textContent = "Файл не выбран";
            wallpaperStatus.textContent = "Не удалось прочитать изображение";
            return;
          }
          const source = `data:${mime};base64,${reader.result.slice(comma + 1)}`;
          wallpaperUrl.value = "";
          validateWallpaper(source, file.name);
        };
        reader.onerror = () => {
          if (wallpaperReader !== reader) return;
          wallpaperReader = null;
          wallpaperFile.value = "";
          wallpaperFileName.textContent = "Файл не выбран";
          wallpaperStatus.textContent = "Не удалось прочитать изображение";
        };
        reader.readAsDataURL(file);
      });
      document.getElementById("clear-wallpaper").onclick = () => {
        if (wallpaperReader && wallpaperReader.readyState === FileReader.LOADING) wallpaperReader.abort();
        wallpaperReader = null;
        cancelWallpaperCheck();
        wallpaperValue.value = "";
        wallpaperUrl.value = "";
        wallpaperFile.value = "";
        wallpaperFileName.textContent = "Файл не выбран";
        wallpaperStatus.textContent = "";
        scheduleSettingsSave(0);
      };
      form.elements.namedItem("wallpaper_blur").addEventListener("input", updateBlurValue);
      const isWallpaperInput = target =>
        target === wallpaperUrl || target === wallpaperFile || target === wallpaperValue;
      form.addEventListener("input", event => {
        if (!isWallpaperInput(event.target)) scheduleSettingsSave();
      });
      form.addEventListener("change", event => {
        if (!isWallpaperInput(event.target)) scheduleSettingsSave(0);
      });
      form.addEventListener("submit", event => {
        event.preventDefault();
        const wallpaper = wallpaperValue.value.trim();
        if (wallpaperUrl.value.trim()) validateWallpaperUrl(wallpaperUrl.value.trim());
        else if (!wallpaperReader && !wallpaperCheckImage) scheduleSettingsSave(0);
      });
      document.getElementById("reset-settings").onclick = () => {
        clearTimeout(settingsSaveTimer);
        settingsSaveTimer = null;
        if (wallpaperReader && wallpaperReader.readyState === FileReader.LOADING) wallpaperReader.abort();
        wallpaperReader = null;
        cancelWallpaperCheck();
        send({ action: "reset" });
      };
      document.getElementById("clear-history").onclick = () => {
        if (confirm("Очистить сохранённую историю посещений и поисковых запросов?")) {
          send({ action: "clear-history" });
        }
      };
      window.ryoSettingsSaved = () => {
        document.getElementById("save-status").textContent = "Сохранено";
        setTimeout(() => document.getElementById("save-status").textContent = "", 1800);
      };
      window.ryoSettingsNotice = message => {
        document.getElementById("save-status").textContent = message;
        setTimeout(() => document.getElementById("save-status").textContent = "", 2200);
      };
    })();
  </script>
</body>
</html>"##;

enum UiEvent {
    ChromeMessage(String),
    SettingsMessage {
        tab_id: usize,
        message: String,
    },
    NewTab(String),
    AddressChanged {
        tab_id: usize,
        url: String,
    },
    PageLoad {
        tab_id: usize,
        url: String,
        loading: bool,
    },
    ResizeWindow(ResizeDirection),
    TitleChanged {
        tab_id: usize,
        title: String,
    },
    FaviconChanged {
        tab_id: usize,
        favicon_url: String,
    },
    Hotkey {
        tab_id: usize,
        action: String,
    },
}

struct Tab {
    id: usize,
    page: WebView,
    url: String,
    title: String,
    favicon_url: String,
    zoom: f64,
    pending_url: Option<String>,
    internal_page: Option<InternalPage>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InternalPage {
    Home,
    Settings,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct SavedTab {
    url: String,
    title: String,
    favicon_url: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct HistoryEntry {
    url: String,
    title: String,
    favicon_url: String,
    visited_at: u64,
}

#[derive(Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct BrowserState {
    tabs: Vec<SavedTab>,
    active_tab: usize,
    recently_closed: Vec<String>,
    history: Vec<HistoryEntry>,
    searches: Vec<String>,
    settings: BrowserSettings,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct BrowserSettings {
    theme: String,
    accent: String,
    compact_mode: bool,
    show_home_button: bool,
    show_page_title: bool,
    restore_session: bool,
    search_engine: String,
    open_popups_in_tabs: bool,
    show_bookmarks: bool,
    show_recent_searches: bool,
    show_recent_sites: bool,
    save_history: bool,
    save_searches: bool,
    allow_autoplay: bool,
    default_zoom: u16,
    wallpaper: String,
    wallpaper_fit: String,
    wallpaper_blur: u8,
}

impl Default for BrowserSettings {
    fn default() -> Self {
        Self {
            theme: "system".to_owned(),
            accent: "#315fc2".to_owned(),
            compact_mode: false,
            show_home_button: true,
            show_page_title: true,
            restore_session: true,
            search_engine: "google".to_owned(),
            open_popups_in_tabs: true,
            show_bookmarks: true,
            show_recent_searches: true,
            show_recent_sites: true,
            save_history: true,
            save_searches: true,
            allow_autoplay: false,
            default_zoom: 100,
            wallpaper: String::new(),
            wallpaper_fit: "cover".to_owned(),
            wallpaper_blur: 0,
        }
    }
}

struct Browser {
    window: Option<Window>,
    toolbar: Option<WebView>,
    tabs: Vec<Tab>,
    active_tab_id: Option<usize>,
    next_tab_id: usize,
    closed_tabs: Vec<String>,
    is_fullscreen: bool,
    settings: BrowserSettings,
    state: BrowserState,
    state_path: Option<PathBuf>,
    startup_warning: Option<String>,
    web_context: Option<WebContext>,
    proxy: EventLoopProxy<UiEvent>,
    last_url: String,
    startup_error: Option<String>,
}

impl Browser {
    fn new(proxy: EventLoopProxy<UiEvent>) -> Self {
        Self {
            window: None,
            toolbar: None,
            tabs: Vec::new(),
            active_tab_id: None,
            next_tab_id: 1,
            closed_tabs: Vec::new(),
            is_fullscreen: false,
            settings: BrowserSettings::default(),
            state: BrowserState::default(),
            state_path: None,
            startup_warning: None,
            web_context: None,
            proxy,
            last_url: String::new(),
            startup_error: None,
        }
    }

    fn initialize(&mut self, event_loop: &ActiveEventLoop) -> Result<(), Box<dyn Error>> {
        #[cfg(target_os = "windows")]
        let window_icon = Some(winit::window::Icon::from_resource(1, None)?);
        #[cfg(not(target_os = "windows"))]
        let window_icon = None;
        let attributes = Window::default_attributes()
            .with_title(APP_TITLE)
            .with_decorations(false)
            .with_resizable(true)
            .with_window_icon(window_icon)
            .with_inner_size(LogicalSize::new(1280.0, 850.0))
            .with_min_inner_size(LogicalSize::new(720.0, 480.0));
        let window = event_loop
            .create_window(attributes)
            .map_err(|error| format!("Не удалось создать окно: {error}"))?;
        let profile = profile_directory()
            .map_err(|error| format!("Не удалось создать профиль браузера: {error}"))?;
        let data_dir = profile
            .parent()
            .ok_or("Не удалось определить папку данных Ryo")?
            .to_path_buf();
        let state_path = data_dir.join("browser_state.json");
        self.state = match load_browser_state(&state_path) {
            Ok(state) => state,
            Err(error) => {
                let message = format!("Не удалось прочитать данные браузера: {error}");
                eprintln!("{message}");
                self.startup_warning = Some(message);
                BrowserState::default()
            }
        };
        self.settings = normalize_settings(self.state.settings.clone());
        self.state.settings = self.settings.clone();
        self.closed_tabs = self.state.recently_closed.clone();
        self.state_path = Some(state_path);
        self.web_context = Some(WebContext::new(Some(profile)));
        let size = window.inner_size().to_logical::<f64>(window.scale_factor());
        let toolbar_height = self.toolbar_height().min(size.height);
        let chrome_proxy = self.proxy.clone();
        let toolbar = WebViewBuilder::new()
            .with_initialization_script(WALLPAPER_LAYOUT_SCRIPT)
            .with_initialization_script(resize_handles_script(true, false))
            .with_bounds(Rect {
                position: LogicalPosition::new(0.0, 0.0).into(),
                size: LogicalSize::new(size.width, toolbar_height).into(),
            })
            .with_html(TOOLBAR_HTML)
            .with_ipc_handler(move |request| {
                let _ = chrome_proxy.send_event(UiEvent::ChromeMessage(request.body().clone()));
            })
            .build_as_child(&window)
            .map_err(|error| format!("Не удалось создать панель браузера WebView2: {error}"))?;

        self.window = Some(window);
        self.toolbar = Some(toolbar);
        if !self.settings.restore_session || self.state.tabs.is_empty() {
            self.create_tab_internal(HOME_URL, APP_TITLE, false, false)
                .map_err(|error| error.to_string())?;
            self.activate_tab(self.tabs[0].id);
        } else {
            let active_index = self.state.active_tab.min(self.state.tabs.len() - 1);
            for (index, saved_tab) in self.state.tabs.clone().iter().enumerate() {
                let url = if is_restorable_url(&saved_tab.url) {
                    saved_tab.url.as_str()
                } else {
                    HOME_URL
                };
                self.create_tab_internal(
                    url,
                    &saved_tab.title,
                    false,
                    index != active_index && internal_page_for_url(url).is_none(),
                )
                .map_err(|error| error.to_string())?;
                if let Some(tab) = self.tabs.last_mut() {
                    tab.favicon_url = if is_supported_favicon_url(&saved_tab.favicon_url) {
                        saved_tab.favicon_url.clone()
                    } else {
                        String::new()
                    };
                }
            }
            self.activate_tab(self.tabs[active_index].id);
        }
        self.persist_state()?;
        if let Some(warning) = self.startup_warning.take() {
            self.set_status(&warning);
        }
        Ok(())
    }

    fn create_tab(&mut self, url: &str) -> Result<(), Box<dyn Error>> {
        self.create_tab_internal(url, "", true, false)?;
        self.persist_state()?;
        Ok(())
    }

    fn create_tab_internal(
        &mut self,
        url: &str,
        title: &str,
        activate: bool,
        defer_load: bool,
    ) -> Result<(), Box<dyn Error>> {
        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let window = self.window.as_ref().ok_or("Окно браузера ещё не создано")?;
        let size = window.inner_size().to_logical::<f64>(window.scale_factor());
        let toolbar_height = self.toolbar_height().min(size.height);
        let page_proxy = self.proxy.clone();
        let popup_proxy = self.proxy.clone();
        let title_proxy = self.proxy.clone();
        let load_proxy = self.proxy.clone();
        let key_proxy = self.proxy.clone();
        #[cfg(not(target_os = "windows"))]
        let settings_proxy = self.proxy.clone();
        let internal_page = internal_page_for_url(url);
        let is_settings_page = internal_page == Some(InternalPage::Settings);
        let settings_ipc_active = Arc::new(AtomicBool::new(is_settings_page && !defer_load));
        let navigation_settings_ipc = settings_ipc_active.clone();
        let settings_page_loaded = Arc::new(AtomicBool::new(false));
        let load_settings_page = settings_page_loaded.clone();
        let context = self
            .web_context
            .as_mut()
            .ok_or("Профиль WebView2 ещё не создан")?;

        let initial_url = if defer_load { HOME_URL } else { url };
        let mut page_builder = WebViewBuilder::new_with_web_context(context)
            .with_bounds(page_bounds(size.width, size.height, toolbar_height))
            .with_autoplay(self.settings.allow_autoplay)
            .with_clipboard(true)
            .with_devtools(true)
            .with_hotkeys_zoom(true)
            .with_navigation_handler(move |url| {
                if is_settings_page
                    && settings_page_loaded.load(Ordering::Relaxed)
                    && url != "about:blank"
                {
                    navigation_settings_ipc.store(false, Ordering::Relaxed);
                }
                if is_allowed_navigation(&url) {
                    let _ = page_proxy.send_event(UiEvent::AddressChanged { tab_id, url });
                    true
                } else {
                    false
                }
            })
            .with_new_window_req_handler(move |url, _features| {
                if is_allowed_navigation(&url) {
                    let _ = popup_proxy.send_event(UiEvent::NewTab(url));
                }
                NewWindowResponse::Deny
            })
            .with_document_title_changed_handler(move |title| {
                let _ = title_proxy.send_event(UiEvent::TitleChanged { tab_id, title });
            })
            .with_on_page_load_handler(move |event, url| {
                let loading = matches!(event, PageLoadEvent::Started);
                if is_settings_page && !loading {
                    load_settings_page.store(true, Ordering::Relaxed);
                }
                let _ = load_proxy.send_event(UiEvent::PageLoad {
                    tab_id,
                    url,
                    loading,
                });
            })
            .with_permission_handler(|_| PermissionResponse::Default);
        if internal_page.is_some() {
            page_builder = page_builder.with_initialization_script(WALLPAPER_LAYOUT_SCRIPT);
        }
        page_builder = page_builder.with_initialization_script(resize_handles_script(false, true));
        page_builder = if initial_url == SETTINGS_URL {
            page_builder.with_html(SETTINGS_PAGE_HTML)
        } else if initial_url == HOME_URL {
            page_builder.with_html(HOME_PAGE_HTML)
        } else {
            page_builder.with_url(initial_url)
        };
        #[cfg(not(target_os = "windows"))]
        {
            page_builder = page_builder.with_ipc_handler(move |request| {
                let message = request.body().clone();
                if let Some(direction) = resize_direction_from_message(&message) {
                    let _ = settings_proxy.send_event(UiEvent::ResizeWindow(direction));
                } else if internal_page == Some(InternalPage::Settings) {
                    let _ = settings_proxy.send_event(UiEvent::SettingsMessage { tab_id, message });
                }
            });
        }
        let page = page_builder
            .build_as_child(window)
            .map_err(|error| format!("Не удалось создать вкладку WebView2: {error}"))?;
        #[cfg(target_os = "windows")]
        match page
            .webview()
            .cast::<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_15>()
        {
            Ok(webview) => {
                let favicon_proxy = self.proxy.clone();
                let favicon_handler =
                    FaviconChangedEventHandler::create(Box::new(move |sender, _args| {
                        if let Some(sender) = sender {
                            match sender.cast::<
                                webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_15,
                            >() {
                                Ok(webview) => {
                                    let mut favicon_uri = PWSTR::null();
                                    match unsafe { webview.FaviconUri(&mut favicon_uri) } {
                                        Ok(()) => {
                                            let favicon_uri =
                                                CoTaskMemPWSTR::from(favicon_uri).to_string();
                                            let favicon_url =
                                                if is_supported_favicon_url(&favicon_uri) {
                                                    favicon_uri
                                                } else {
                                                    String::new()
                                                };
                                            let _ = favicon_proxy.send_event(
                                                UiEvent::FaviconChanged {
                                                    tab_id,
                                                    favicon_url,
                                                },
                                            );
                                        }
                                        Err(error) => {
                                            eprintln!("Не удалось получить значок сайта: {error}");
                                        }
                                    }
                                }
                                Err(error) => {
                                    eprintln!("Не удалось получить значок сайта: {error}");
                                }
                            }
                        }
                        Ok(())
                    }));
                let mut token = 0;
                if let Err(error) =
                    unsafe { webview.add_FaviconChanged(&favicon_handler, &mut token) }
                {
                    eprintln!("Не удалось подключить значки сайтов: {error}");
                }
            }
            Err(error) => {
                eprintln!("WebView2 не поддерживает значки сайтов: {error}");
            }
        }
        #[cfg(target_os = "windows")]
        self.attach_page_message_handler(&page, tab_id, settings_ipc_active.clone())?;
        let zoom = self.settings.default_zoom as f64 / 100.0;
        if let Err(error) = page.zoom(zoom) {
            eprintln!("Не удалось применить масштаб новой вкладки: {error}");
        }

        #[cfg(target_os = "windows")]
        {
            let controller = page.controller();
            let handler =
                AcceleratorKeyPressedEventHandler::create(Box::new(move |_sender, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let mut event_kind = Default::default();
                    let mut virtual_key = 0;
                    unsafe {
                        args.KeyEventKind(&mut event_kind)?;
                        if event_kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN {
                            return Ok(());
                        }
                        args.VirtualKey(&mut virtual_key)?;
                    }
                    let control = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
                    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 };
                    let alt = unsafe { GetKeyState(VK_MENU.0 as i32) < 0 };
                    if let Some(action) = accelerator_action(virtual_key, control, shift, alt) {
                        unsafe { args.SetHandled(true)? };
                        let _ = key_proxy.send_event(UiEvent::Hotkey { tab_id, action });
                    }
                    Ok(())
                }));
            let mut token = 0;
            unsafe {
                controller
                    .add_AcceleratorKeyPressed(&handler, &mut token)
                    .map_err(|error| {
                        format!("Не удалось подключить горячие клавиши вкладки: {error}")
                    })?;
            }
        }

        if let Err(error) = page.set_visible(activate) {
            eprintln!("Не удалось изменить видимость вкладки: {error}");
        }
        self.tabs.push(Tab {
            id: tab_id,
            page,
            url: url.to_owned(),
            title: title.to_owned(),
            favicon_url: String::new(),
            zoom,
            pending_url: (defer_load && url != HOME_URL).then(|| url.to_owned()),
            internal_page,
        });
        if activate {
            self.activate_tab(tab_id);
        }
        self.update_tabs_ui();
        Ok(())
    }

    #[cfg(target_os = "windows")]
    fn attach_page_message_handler(
        &self,
        page: &WebView,
        tab_id: usize,
        settings_ipc_active: Arc<AtomicBool>,
    ) -> Result<(), Box<dyn Error>> {
        let webview = unsafe { page.controller().CoreWebView2()? };
        let proxy = self.proxy.clone();
        let handler = WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut message = PWSTR::null();
                if let Err(error) = unsafe { args.TryGetWebMessageAsString(&mut message) } {
                    eprintln!("Не удалось прочитать сообщение страницы: {error}");
                    return Ok(());
                }
                let message = CoTaskMemPWSTR::from(message).to_string();
                if let Some(direction) = resize_direction_from_message(&message) {
                    if unsafe { GetKeyState(VK_LBUTTON.0 as i32) } < 0 {
                        if let Err(error) = proxy.send_event(UiEvent::ResizeWindow(direction)) {
                            eprintln!(
                                "Не удалось передать команду изменения размера окна: {error}"
                            );
                        }
                    }
                    return Ok(());
                }
                if !settings_ipc_active.load(Ordering::Relaxed) {
                    return Ok(());
                }
                if let Err(error) = proxy.send_event(UiEvent::SettingsMessage { tab_id, message }) {
                    eprintln!("Не удалось передать команду настроек: {error}");
                }
            }
            Ok(())
        }));
        let mut token = 0;
        unsafe {
            webview.add_WebMessageReceived(&handler, &mut token)?;
        }
        Ok(())
    }

    fn handle_chrome_message(&mut self, message: &str, event_loop: &ActiveEventLoop) {
        let value: Value = match serde_json::from_str(message) {
            Ok(value) => value,
            Err(error) => {
                self.set_status(&format!("Ошибка команды панели: {error}"));
                return;
            }
        };
        let Some(action) = value.get("action").and_then(Value::as_str) else {
            self.set_status("Неизвестная команда панели браузера");
            return;
        };
        if let Some(hotkey) = action.strip_prefix("hotkey:") {
            self.handle_hotkey(hotkey, event_loop);
            return;
        }
        match action {
            "navigate" => {
                let Some(input) = value.get("url").and_then(Value::as_str) else {
                    self.set_status("Введите адрес сайта или поисковый запрос");
                    return;
                };
                match normalize_address_with_engine(input, &self.settings.search_engine) {
                    Ok(url) => self.navigate(&url),
                    Err(error) => self.set_status(&error),
                }
            }
            "back" => self.go_back(),
            "forward" => self.go_forward(),
            "reload" => self.reload_active_page(),
            "home" => self.navigate(HOME_URL),
            "settings" => self.open_settings(),
            "new-tab" => self.open_new_tab("about:blank"),
            "minimize-window" => {
                if let Some(window) = &self.window {
                    window.set_minimized(true);
                }
            }
            "toggle-maximize" => self.toggle_maximize(),
            "resize-window" => {
                let direction = value
                    .get("direction")
                    .and_then(Value::as_str)
                    .and_then(resize_direction);
                if let Some(direction) = direction {
                    self.resize_window(direction);
                } else {
                    self.set_status("Неизвестное направление изменения размера окна");
                }
            }
            "drag-window" => {
                if let Some(window) = &self.window {
                    if let Err(error) = window.drag_window() {
                        self.set_status(&format!("Не удалось переместить окно: {error}"));
                    }
                }
            }
            "close-window" => event_loop.exit(),
            "ready" => {
                self.update_tabs_ui();
                self.set_address(&self.last_url);
                self.update_toolbar_settings();
                self.update_window_controls();
            }
            "find" => {
                if let Some(text) = value.get("url").and_then(Value::as_str) {
                    if let Ok(find) = serde_json::from_str::<Value>(text) {
                        let query = find.get("text").and_then(Value::as_str).unwrap_or("");
                        let previous =
                            find.get("direction").and_then(Value::as_str) == Some("previous");
                        self.find_in_page(query, previous);
                    }
                }
            }
            _ if action.starts_with("select-tab:") => {
                if let Some(id) = action
                    .strip_prefix("select-tab:")
                    .and_then(|id| id.parse().ok())
                {
                    self.activate_tab(id);
                }
            }
            _ if action.starts_with("close-tab:") => {
                if let Some(id) = action
                    .strip_prefix("close-tab:")
                    .and_then(|id| id.parse().ok())
                {
                    self.close_tab(id, event_loop);
                }
            }
            _ => self.set_status("Неизвестная команда панели браузера"),
        }
    }

    fn navigate(&mut self, url: &str) {
        let Some(page) = self.active_page() else {
            return;
        };
        let result = load_internal_or_web_page(page, url);
        match result {
            Ok(()) => {
                if let Some(tab) = self
                    .tabs
                    .iter_mut()
                    .find(|tab| Some(tab.id) == self.active_tab_id)
                {
                    tab.url = url.to_owned();
                    tab.internal_page = internal_page_for_url(url);
                    tab.pending_url = None;
                }
                self.last_url = url.to_owned();
                self.set_address(url);
                self.set_status("Загрузка…");
            }
            Err(error) => self.set_status(&format!("Не удалось открыть страницу: {error}")),
        }
    }

    fn reload_active_page(&mut self) {
        let result = self
            .tabs
            .iter()
            .find(|tab| Some(tab.id) == self.active_tab_id)
            .map(
                |tab| match internal_page_for_reload(&tab.url, tab.internal_page) {
                    Some(internal_page) => tab.page.load_html(internal_page_html(internal_page)),
                    None => tab.page.reload(),
                },
            );
        let Some(result) = result else {
            return;
        };
        if let Err(error) = result {
            self.set_status(&format!("Не удалось обновить страницу: {error}"));
        }
    }

    fn go_back(&mut self) {
        match self.active_page().map(WebView::can_go_back) {
            Some(Ok(true)) => self.run_page_action("Не удалось вернуться назад", WebView::go_back),
            Some(Ok(false)) => self.set_status("Нет предыдущей страницы"),
            Some(Err(error)) => self.set_status(&format!("Ошибка истории: {error}")),
            None => {}
        }
    }

    fn go_forward(&mut self) {
        match self.active_page().map(WebView::can_go_forward) {
            Some(Ok(true)) => {
                self.run_page_action("Не удалось перейти вперёд", WebView::go_forward)
            }
            Some(Ok(false)) => self.set_status("Нет следующей страницы"),
            Some(Err(error)) => self.set_status(&format!("Ошибка истории: {error}")),
            None => {}
        }
    }

    fn run_page_action(
        &mut self,
        error_prefix: &str,
        action: impl FnOnce(&WebView) -> wry::Result<()>,
    ) {
        if let Some(page) = self.active_page() {
            if let Err(error) = action(page) {
                self.set_status(&format!("{error_prefix}: {error}"));
            }
        }
    }

    fn set_address(&self, address: &str) {
        self.run_toolbar_script(&format!(
            "window.ryoSetAddress({});",
            js_string(display_address(address))
        ));
    }

    fn set_status(&self, status: &str) {
        self.run_toolbar_script(&format!("window.ryoSetStatus({});", js_string(status)));
    }

    fn set_title(&self, title: &str) {
        self.run_toolbar_script(&format!("window.ryoSetTitle({});", js_string(title)));
    }

    fn run_toolbar_script(&self, script: &str) {
        if let Some(toolbar) = &self.toolbar {
            if let Err(error) = toolbar.evaluate_script(script) {
                eprintln!("Не удалось обновить панель Ryo: {error}");
            }
        }
    }

    fn toggle_maximize(&self) {
        if let Some(window) = &self.window {
            window.set_maximized(!window.is_maximized());
            self.update_window_controls();
        }
    }

    fn resize_window(&self, direction: ResizeDirection) {
        let Some(window) = &self.window else {
            return;
        };
        if self.is_fullscreen || window.is_maximized() {
            return;
        }
        if let Err(error) = window.drag_resize_window(direction) {
            self.set_status(&format!("Не удалось изменить размер окна: {error}"));
        }
    }

    fn update_window_controls(&self) {
        if let Some(window) = &self.window {
            self.run_toolbar_script(&format!(
                "window.ryoSetMaximized({});",
                window.is_maximized()
            ));
        }
    }

    fn update_webview_bounds(&self, width: f64, height: f64) {
        let toolbar_height = self.toolbar_height().min(height);
        if let Some(toolbar) = &self.toolbar {
            if let Err(error) = toolbar.set_bounds(Rect {
                position: LogicalPosition::new(0.0, 0.0).into(),
                size: LogicalSize::new(width, toolbar_height).into(),
            }) {
                eprintln!("Не удалось изменить размер панели Ryo: {error}");
            }
        }
        for tab in &self.tabs {
            if let Err(error) = tab
                .page
                .set_bounds(page_bounds(width, height, toolbar_height))
            {
                eprintln!("Не удалось изменить размер страницы: {error}");
            }
        }
        self.update_wallpaper_layout();
    }

    fn wallpaper_layout_script(&self) -> Option<String> {
        let window = self.window.as_ref()?;
        let size = window.inner_size().to_logical::<f64>(window.scale_factor());
        Some(format!(
            "window.ryoSetWallpaperLayout({}, {});",
            size.width, size.height
        ))
    }

    fn update_wallpaper_layout(&self) {
        if let Some(script) = self.wallpaper_layout_script() {
            self.run_toolbar_script(&script);
        }
        let Some(tab) = self
            .tabs
            .iter()
            .find(|tab| Some(tab.id) == self.active_tab_id && tab.internal_page.is_some())
        else {
            return;
        };
        if let Some(script) = self.wallpaper_layout_script() {
            if let Err(error) = tab.page.evaluate_script(&script) {
                eprintln!("Не удалось обновить единый фон страницы: {error}");
            }
        }
    }

    fn handle_event(&mut self, event: UiEvent, event_loop: &ActiveEventLoop) {
        match event {
            UiEvent::ChromeMessage(message) => self.handle_chrome_message(&message, event_loop),
            UiEvent::SettingsMessage { tab_id, message } => {
                self.handle_settings_message(tab_id, &message)
            }
            UiEvent::ResizeWindow(direction) => self.resize_window(direction),
            UiEvent::NewTab(url) => {
                let result = if self.settings.open_popups_in_tabs {
                    self.create_tab(&url)
                } else {
                    self.navigate(&url);
                    Ok(())
                };
                if let Err(error) = result {
                    self.set_status(&format!("Не удалось создать вкладку: {error}"));
                }
            }
            UiEvent::AddressChanged { tab_id, url } => {
                if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                    if tab.pending_url.is_some() {
                        return;
                    }
                    if is_internal_document_load(&tab.url, &url) {
                        if tab.internal_page.is_none() {
                            tab.internal_page = internal_page_for_url(&tab.url);
                        }
                        return;
                    }
                    if tab.url != url {
                        tab.favicon_url.clear();
                    }
                    tab.internal_page = None;
                    tab.url = url.clone();
                }
                if self.active_tab_id == Some(tab_id) {
                    self.last_url = url.clone();
                    self.set_address(&url);
                    self.update_tabs_ui();
                }
            }
            UiEvent::PageLoad {
                tab_id,
                url,
                loading,
            } => {
                let logical_url =
                    if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                        if tab.pending_url.is_some() {
                            return;
                        }
                        if is_internal_document_load(&tab.url, &url) {
                            if tab.internal_page.is_none() {
                                tab.internal_page = internal_page_for_url(&tab.url);
                            }
                            tab.url.clone()
                        } else {
                            if tab.url != url {
                                tab.favicon_url.clear();
                            }
                            tab.internal_page = None;
                            tab.url = url.clone();
                            url.clone()
                        }
                    } else {
                        return;
                    };
                if !loading {
                    self.record_visit(tab_id, &url);
                }
                if self.active_tab_id == Some(tab_id) {
                    self.last_url = logical_url.clone();
                    self.set_address(&logical_url);
                    self.set_status(if loading {
                        "Загрузка…"
                    } else {
                        "Готово"
                    });
                    self.update_tabs_ui();
                    if !loading {
                        self.update_home_activity(true);
                        self.update_settings_page(tab_id, None);
                    }
                }
            }
            UiEvent::TitleChanged { tab_id, title } => {
                if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                    if tab.pending_url.is_some() {
                        return;
                    }
                    tab.title = title.clone();
                }
                self.update_history_title(tab_id, &title);
                if self.active_tab_id == Some(tab_id) {
                    let window_title = if title.is_empty() || title == APP_TITLE {
                        APP_TITLE.to_owned()
                    } else {
                        format!("{title} — {APP_TITLE}")
                    };
                    if let Some(window) = &self.window {
                        window.set_title(&window_title);
                    }
                    self.set_title(&title);
                    self.update_tabs_ui();
                    self.update_home_activity(false);
                }
                if let Err(error) = self.persist_state() {
                    self.set_status(&format!("Не удалось сохранить состояние: {error}"));
                }
            }
            UiEvent::FaviconChanged {
                tab_id,
                favicon_url,
            } => {
                let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) else {
                    return;
                };
                if tab.pending_url.is_some() {
                    return;
                }
                let url = tab.url.clone();
                tab.favicon_url = favicon_url.clone();
                if let Some(entry) = self
                    .state
                    .history
                    .iter_mut()
                    .rev()
                    .find(|entry| entry.url == url)
                {
                    entry.favicon_url = favicon_url;
                }
                self.update_tabs_ui();
                self.update_home_activity(false);
                if let Err(error) = self.persist_state() {
                    self.set_status(&format!("Не удалось сохранить значок сайта: {error}"));
                }
            }
            UiEvent::Hotkey { tab_id, action } => {
                if self.active_tab_id == Some(tab_id) {
                    self.handle_hotkey(&action, event_loop);
                }
            }
        }
    }

    fn active_page(&self) -> Option<&WebView> {
        self.tabs
            .iter()
            .find(|tab| Some(tab.id) == self.active_tab_id)
            .map(|tab| &tab.page)
    }

    fn open_new_tab(&mut self, url: &str) {
        if let Err(error) = self.create_tab(url) {
            self.set_status(&format!("Не удалось создать вкладку: {error}"));
        } else if url == "about:blank" {
            self.focus_address();
        }
    }

    fn open_settings(&mut self) {
        if let Some(tab_id) = self
            .tabs
            .iter()
            .find(|tab| tab.internal_page == Some(InternalPage::Settings))
            .map(|tab| tab.id)
        {
            self.activate_tab(tab_id);
        } else if let Err(error) = self.create_tab(SETTINGS_URL) {
            self.set_status(&format!("Не удалось открыть настройки: {error}"));
        }
    }

    fn handle_settings_message(&mut self, tab_id: usize, message: &str) {
        if !self.tabs.iter().any(|tab| tab.id == tab_id) {
            return;
        }
        let value: Value = match serde_json::from_str(message) {
            Ok(value) => value,
            Err(error) => {
                let message = format!("Некорректные настройки: {error}");
                self.set_status(&message);
                self.update_settings_page(tab_id, Some(&message));
                return;
            }
        };
        match value.get("action").and_then(Value::as_str) {
            Some("save") => {
                let Some(value) = value.get("settings") else {
                    self.set_status("Не переданы значения настроек");
                    self.update_settings_page(tab_id, Some("Не переданы настройки"));
                    return;
                };
                let settings: BrowserSettings = match serde_json::from_value(value.clone()) {
                    Ok(settings) => settings,
                    Err(error) => {
                        let message = format!("Некорректные настройки: {error}");
                        self.set_status(&message);
                        self.update_settings_page(tab_id, Some(&message));
                        return;
                    }
                };
                let settings = match validate_settings(settings) {
                    Ok(settings) => settings,
                    Err(error) => {
                        self.set_status(&error);
                        self.update_settings_page(tab_id, Some(&error));
                        return;
                    }
                };
                if let Err(error) = self.apply_settings(settings) {
                    self.set_status(&format!("Настройки применены, но не сохранены: {error}"));
                    self.update_settings_page(tab_id, Some("Ошибка сохранения"));
                    return;
                }
                self.update_settings_page(tab_id, Some("Сохранено"));
            }
            Some("reset") => {
                if let Err(error) = self.apply_settings(BrowserSettings::default()) {
                    self.set_status(&format!("Настройки сброшены, но не сохранены: {error}"));
                    self.update_settings_page(tab_id, Some("Ошибка сохранения"));
                    return;
                }
                self.update_settings_page(tab_id, Some("Настройки сброшены"));
            }
            Some("clear-history") => {
                clear_history(&mut self.state);
                if let Err(error) = self.persist_state() {
                    self.set_status(&format!("Не удалось сохранить состояние: {error}"));
                    self.update_settings_page(tab_id, Some("Ошибка сохранения"));
                    return;
                }
                self.update_home_activity(false);
                self.update_settings_page(tab_id, Some("История и запросы очищены"));
            }
            _ => {
                self.set_status("Неизвестная команда настроек");
                self.update_settings_page(tab_id, Some("Неизвестная команда настроек"));
            }
        }
    }

    fn apply_settings(&mut self, settings: BrowserSettings) -> Result<(), Box<dyn Error>> {
        self.settings = settings;
        self.state.settings = self.settings.clone();
        self.update_toolbar_settings();
        self.update_home_activity(true);
        let settings_tabs: Vec<usize> = self
            .tabs
            .iter()
            .filter(|tab| tab.internal_page == Some(InternalPage::Settings))
            .map(|tab| tab.id)
            .collect();
        for tab_id in settings_tabs {
            self.update_settings_page(tab_id, None);
        }
        if let Some(window) = &self.window {
            let size = window.inner_size().to_logical::<f64>(window.scale_factor());
            self.update_webview_bounds(size.width, size.height);
        }
        for tab in &mut self.tabs {
            tab.zoom = self.settings.default_zoom as f64 / 100.0;
            if let Err(error) = tab.page.zoom(tab.zoom) {
                eprintln!("Не удалось применить масштаб страницы: {error}");
            }
        }
        self.persist_state()
    }

    fn update_toolbar_settings(&self) {
        let settings =
            serde_json::to_string(&self.settings).expect("настройки браузера сериализуются");
        let mut script = format!("window.ryoApplySettings({settings});");
        if let Some(layout) = self.wallpaper_layout_script() {
            script.push_str(&layout);
        }
        self.run_toolbar_script(&script);
    }

    fn toolbar_height(&self) -> f64 {
        if self.settings.compact_mode {
            COMPACT_TOOLBAR_HEIGHT
        } else {
            TOOLBAR_HEIGHT
        }
    }

    fn update_settings_page(&self, tab_id: usize, notice: Option<&str>) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == tab_id) else {
            return;
        };
        if tab.internal_page != Some(InternalPage::Settings) {
            return;
        }
        let settings =
            serde_json::to_string(&self.settings).expect("настройки браузера сериализуются");
        let mut script = format!("window.ryoSetSettings({settings});");
        if let Some(layout) = self.wallpaper_layout_script() {
            script.push_str(&layout);
        }
        if let Some(notice) = notice {
            script.push_str(&format!("window.ryoSettingsNotice({});", js_string(notice)));
        }
        if let Err(error) = tab.page.evaluate_script(&script) {
            eprintln!("Не удалось обновить вкладку настроек: {error}");
        }
    }

    fn activate_tab(&mut self, tab_id: usize) {
        if !self.tabs.iter().any(|tab| tab.id == tab_id) {
            return;
        }
        let pending_url = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .and_then(|tab| tab.pending_url.take());
        if let Some(url) = pending_url {
            if let Some(tab) = self.tabs.iter().find(|tab| tab.id == tab_id) {
                let result = load_internal_or_web_page(&tab.page, &url);
                if let Err(error) = result {
                    if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                        tab.pending_url = Some(url);
                    }
                    self.set_status(&format!("Не удалось восстановить вкладку: {error}"));
                }
            }
        }
        self.active_tab_id = Some(tab_id);
        for tab in &self.tabs {
            if let Err(error) = tab.page.set_visible(tab.id == tab_id) {
                eprintln!("Не удалось переключить вкладку: {error}");
            }
        }
        if let Some(tab) = self.tabs.iter().find(|tab| tab.id == tab_id) {
            self.last_url = tab.url.clone();
            self.set_address(&tab.url);
            self.set_title(&tab.title);
            self.set_status("Готово");
            if let Some(window) = &self.window {
                let title = if tab.title.is_empty() || tab.title == APP_TITLE {
                    APP_TITLE.to_owned()
                } else {
                    format!("{} — {APP_TITLE}", tab.title)
                };
                window.set_title(&title);
            }
            if let Err(error) = tab.page.focus() {
                eprintln!("Не удалось передать фокус вкладке: {error}");
            }
        }
        self.update_tabs_ui();
        self.update_home_activity(true);
        self.update_settings_page(tab_id, None);
        if let Err(error) = self.persist_state() {
            self.set_status(&format!("Не удалось сохранить вкладки: {error}"));
        }
    }

    fn close_tab(&mut self, tab_id: usize, event_loop: &ActiveEventLoop) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        if self.tabs.len() == 1 {
            event_loop.exit();
            return;
        }
        let was_active = self.active_tab_id == Some(tab_id);
        let tab = self.tabs.remove(index);
        if tab.url != "about:blank" {
            self.closed_tabs.push(tab.url);
            self.closed_tabs.truncate(10);
        }
        if was_active {
            let new_index = index.min(self.tabs.len() - 1);
            self.activate_tab(self.tabs[new_index].id);
        } else {
            self.update_tabs_ui();
        }
        if let Err(error) = self.persist_state() {
            self.set_status(&format!("Не удалось сохранить вкладки: {error}"));
        }
    }

    fn handle_hotkey(&mut self, action: &str, event_loop: &ActiveEventLoop) {
        if let Some(id) = action
            .strip_prefix("select-tab:")
            .and_then(|n| n.parse::<usize>().ok())
        {
            if let Some(tab_id) = tab_id_for_shortcut(&self.tabs, id) {
                self.activate_tab(tab_id);
            }
            return;
        }
        if let Some(id) = action
            .strip_prefix("close-tab:")
            .and_then(|n| n.parse::<usize>().ok())
        {
            self.close_tab(id, event_loop);
            return;
        }
        match action {
            "new-tab" => self.open_new_tab("about:blank"),
            "reopen-tab" => {
                if let Some(url) = self.closed_tabs.pop() {
                    self.open_new_tab(&url);
                } else {
                    self.open_new_tab("about:blank");
                }
            }
            "close-tab" => {
                if let Some(id) = self.active_tab_id {
                    self.close_tab(id, event_loop);
                }
            }
            "close-window" => event_loop.exit(),
            "focus-address" => self.focus_address(),
            "reload" => self.reload_active_page(),
            "back" => self.go_back(),
            "forward" => self.go_forward(),
            "home" => self.navigate(HOME_URL),
            "settings" => self.open_settings(),
            "next-tab" | "previous-tab" => self.cycle_tab(action == "previous-tab"),
            "find" => self.run_toolbar_script("window.ryoOpenFind();"),
            "find-next" | "find-previous" => self.move_find(action == "find-previous"),
            "zoom-in" => self.change_zoom(0.1),
            "zoom-out" => self.change_zoom(-0.1),
            "zoom-reset" => self.set_zoom(1.0),
            "print" => self.run_page_action("Не удалось открыть печать", WebView::print),
            "devtools" => {
                if let Some(page) = self.active_page() {
                    page.open_devtools();
                }
            }
            "fullscreen" => self.toggle_fullscreen(),
            _ => {}
        }
    }

    fn toggle_fullscreen(&mut self) {
        self.is_fullscreen = !self.is_fullscreen;
        if let Some(window) = &self.window {
            window.set_fullscreen(self.is_fullscreen.then_some(Fullscreen::Borderless(None)));
        }
    }

    fn cycle_tab(&mut self, backwards: bool) {
        if self.tabs.len() < 2 {
            return;
        }
        let current = self
            .tabs
            .iter()
            .position(|tab| Some(tab.id) == self.active_tab_id)
            .unwrap_or(0);
        let next = if backwards {
            (current + self.tabs.len() - 1) % self.tabs.len()
        } else {
            (current + 1) % self.tabs.len()
        };
        self.activate_tab(self.tabs[next].id);
    }

    fn focus_address(&self) {
        self.run_toolbar_script("window.ryoFocusAddress();");
    }

    fn find_in_page(&self, text: &str, previous: bool) {
        let script = format!(
            "window.find({}, false, {}, true, false, false, false);",
            js_string(text),
            if previous { "true" } else { "false" }
        );
        if let Some(page) = self.active_page() {
            if let Err(error) = page.evaluate_script(&script) {
                self.set_status(&format!("Не удалось найти текст: {error}"));
            }
        }
    }

    fn move_find(&self, previous: bool) {
        self.run_toolbar_script(&format!(
            "window.ryoFindMove({});",
            if previous { "true" } else { "false" }
        ));
    }

    fn change_zoom(&mut self, amount: f64) {
        let Some(id) = self.active_tab_id else { return };
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        tab.zoom = (tab.zoom + amount).clamp(0.25, 5.0);
        if let Err(error) = tab.page.zoom(tab.zoom) {
            self.set_status(&format!("Не удалось изменить масштаб: {error}"));
        }
    }

    fn set_zoom(&mut self, zoom: f64) {
        let Some(id) = self.active_tab_id else { return };
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        tab.zoom = zoom;
        if let Err(error) = tab.page.zoom(zoom) {
            self.set_status(&format!("Не удалось изменить масштаб: {error}"));
        }
    }

    fn record_visit(&mut self, tab_id: usize, url: &str) {
        let Ok(parsed) = Url::parse(url) else {
            return;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            return;
        }
        let (title, favicon_url) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| (tab.title.clone(), tab.favicon_url.clone()))
            .unwrap_or_default();
        let visited_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        if self.settings.save_history {
            self.state.history.push(HistoryEntry {
                url: url.to_owned(),
                title,
                favicon_url,
                visited_at,
            });
            if self.state.history.len() > MAX_HISTORY_ENTRIES {
                let excess = self.state.history.len() - MAX_HISTORY_ENTRIES;
                self.state.history.drain(..excess);
            }
        }
        if self.settings.save_searches {
            if let Some(query) = search_query_from_url(url) {
                self.state
                    .searches
                    .retain(|previous| !previous.eq_ignore_ascii_case(&query));
                self.state.searches.insert(0, query);
                self.state.searches.truncate(MAX_SEARCH_ENTRIES);
            }
        }
        if let Err(error) = self.persist_state() {
            self.set_status(&format!("Не удалось сохранить историю: {error}"));
        }
    }

    fn update_history_title(&mut self, tab_id: usize, title: &str) {
        let Some(url) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| tab.url.as_str())
        else {
            return;
        };
        if let Some(entry) = self
            .state
            .history
            .iter_mut()
            .rev()
            .find(|entry| entry.url == url)
        {
            entry.title = title.to_owned();
        }
    }

    fn update_home_activity(&self, apply_settings: bool) {
        let Some(tab) = self
            .tabs
            .iter()
            .find(|tab| Some(tab.id) == self.active_tab_id)
        else {
            return;
        };
        if tab.url != HOME_URL || tab.pending_url.is_some() {
            return;
        }
        let searches: Vec<&str> = self
            .state
            .searches
            .iter()
            .take(8)
            .map(String::as_str)
            .collect();
        let recent_pages: Vec<Value> = self
            .state
            .history
            .iter()
            .rev()
            .take(8)
            .map(|entry| {
                serde_json::json!({
                    "url": entry.url,
                    "title": entry.title,
                    "favicon_url": entry.favicon_url,
                })
            })
            .collect();
        let activity = format!(
            "window.ryoSetActivity({}, {});",
            serde_json::to_string(&searches).expect("история запросов сериализуется"),
            serde_json::to_string(&recent_pages).expect("история посещений сериализуется")
        );
        let script = if apply_settings {
            let settings =
                serde_json::to_string(&self.settings).expect("настройки браузера сериализуются");
            let mut script = format!("window.ryoApplySettings({settings});");
            if let Some(layout) = self.wallpaper_layout_script() {
                script.push_str(&layout);
            }
            script.push_str(&activity);
            script
        } else {
            activity
        };
        if let Err(error) = tab.page.evaluate_script(&script) {
            eprintln!("Не удалось обновить недавние действия на главной: {error}");
        }
    }

    fn persist_state(&mut self) -> Result<(), Box<dyn Error>> {
        self.state.tabs = self
            .tabs
            .iter()
            .map(|tab| SavedTab {
                url: tab.url.clone(),
                title: tab.title.clone(),
                favicon_url: tab.favicon_url.clone(),
            })
            .collect();
        self.state.active_tab = self
            .tabs
            .iter()
            .position(|tab| Some(tab.id) == self.active_tab_id)
            .unwrap_or(0);
        self.state.recently_closed = self.closed_tabs.clone();
        let Some(path) = &self.state_path else {
            return Ok(());
        };
        save_browser_state(path, &self.state)
    }

    fn update_tabs_ui(&self) {
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .map(|tab| {
                serde_json::json!({
                    "id": tab.id,
                    "url": tab.url,
                    "favicon_url": tab.favicon_url,
                    "title": if tab.title.is_empty() {
                        match tab.url.as_str() {
                            HOME_URL => APP_TITLE,
                            SETTINGS_URL => "Настройки",
                            _ => &tab.url,
                        }
                    } else {
                        &tab.title
                    },
                })
            })
            .collect();
        let script = format!(
            "window.ryoSetTabs({}, {});",
            serde_json::to_string(&tabs).expect("список вкладок сериализуется"),
            self.active_tab_id.unwrap_or(0)
        );
        self.run_toolbar_script(&script);
    }
}

impl ApplicationHandler<UiEvent> for Browser {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        if let Err(error) = self.initialize(event_loop) {
            let message = format!("Не удалось запустить браузер Ryo: {error}");
            eprintln!("{message}");
            self.startup_error = Some(message);
            event_loop.exit();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UiEvent) {
        self.handle_event(event, event_loop);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(window) = &self.window {
                    let size = size.to_logical::<f64>(window.scale_factor());
                    self.update_webview_bounds(size.width, size.height);
                }
                self.update_window_controls();
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(window) = &self.window {
                    let size = window.inner_size().to_logical::<f64>(window.scale_factor());
                    self.update_webview_bounds(size.width, size.height);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let active_url = match self.active_page().map(WebView::url) {
            Some(Ok(url)) => Some(url),
            Some(Err(error)) => {
                eprintln!("Не удалось получить адрес страницы: {error}");
                None
            }
            None => None,
        };
        let is_internal_document = self.tabs.iter().any(|tab| {
            Some(tab.id) == self.active_tab_id
                && (tab.internal_page.is_some() || uses_embedded_html(&tab.url))
        });
        if let Some(url) = active_url
            .filter(|url| !(is_internal_document && url == "about:blank") && *url != self.last_url)
        {
            self.last_url = url.clone();
            if let Some(tab) = self
                .tabs
                .iter_mut()
                .find(|tab| Some(tab.id) == self.active_tab_id)
            {
                tab.url = url.clone();
            }
            self.set_address(&url);
            self.update_tabs_ui();
            if let Err(error) = self.persist_state() {
                self.set_status(&format!("Не удалось сохранить историю: {error}"));
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(500),
        ));
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Err(error) = self.persist_state() {
            eprintln!("Не удалось сохранить состояние Ryo: {error}");
        }
        self.toolbar.take();
        self.tabs.clear();
        self.web_context.take();
        self.window.take();
    }
}

fn page_bounds(width: f64, height: f64, toolbar_height: f64) -> Rect {
    Rect {
        position: LogicalPosition::new(0.0, toolbar_height).into(),
        size: LogicalSize::new(width, (height - toolbar_height).max(0.0)).into(),
    }
}

fn tab_id_for_shortcut(tabs: &[Tab], number: usize) -> Option<usize> {
    let index = tab_index_for_shortcut(tabs.len(), number)?;
    tabs.get(index).map(|tab| tab.id)
}

fn tab_index_for_shortcut(tab_count: usize, number: usize) -> Option<usize> {
    if number == 9 {
        tab_count.checked_sub(1)
    } else {
        let index = number.checked_sub(1)?;
        (index < tab_count).then_some(index)
    }
}

fn accelerator_action(key: u32, control: bool, shift: bool, alt: bool) -> Option<String> {
    if control && !alt {
        let action = match key {
            0x54 => {
                if shift {
                    "reopen-tab".to_owned()
                } else {
                    "new-tab".to_owned()
                }
            }
            0x57 => {
                if shift {
                    "close-window".to_owned()
                } else {
                    "close-tab".to_owned()
                }
            }
            0x4c => "focus-address".to_owned(),
            0x52 => "reload".to_owned(),
            0x46 => "find".to_owned(),
            0x47 => {
                if shift {
                    "find-previous".to_owned()
                } else {
                    "find-next".to_owned()
                }
            }
            0x09 => {
                if shift {
                    "previous-tab".to_owned()
                } else {
                    "next-tab".to_owned()
                }
            }
            0x21 => "previous-tab".to_owned(),
            0x22 => "next-tab".to_owned(),
            0x30..=0x39 if !shift => {
                let number = (key - 0x30) as usize;
                if number == 0 {
                    "zoom-reset".to_owned()
                } else {
                    format!("select-tab:{number}")
                }
            }
            0x50 => "print".to_owned(),
            0x49 if shift => "devtools".to_owned(),
            0xbc if !shift => "settings".to_owned(),
            0xbb | 0x6b => "zoom-in".to_owned(),
            0xbd | 0x6d => "zoom-out".to_owned(),
            _ => return None,
        };
        return Some(action);
    }

    if alt && !control && !shift {
        return match key {
            0x25 => Some("back".to_owned()),
            0x27 => Some("forward".to_owned()),
            0x24 => Some("home".to_owned()),
            _ => None,
        };
    }

    if !control && !alt && !shift {
        return match key {
            0x74 => Some("reload".to_owned()),
            0x75 => Some("focus-address".to_owned()),
            0x7a => Some("fullscreen".to_owned()),
            0x7b => Some("devtools".to_owned()),
            _ => None,
        };
    }
    None
}

fn application_data_directory() -> Result<PathBuf, Box<dyn Error>> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or("Не найдена системная папка LOCALAPPDATA")?;
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|home| {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
        })
        .ok_or("Не найдена домашняя папка пользователя")?;
    #[cfg(target_os = "linux")]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("share"))
        })
        .ok_or("Не найдена папка пользовательских данных")?;

    let path = base.join("Ryo");
    fs::create_dir_all(&path)?;
    Ok(path)
}

fn profile_directory() -> Result<PathBuf, Box<dyn Error>> {
    let path = application_data_directory()?.join("WebView2");
    fs::create_dir_all(&path)?;
    Ok(path)
}

fn load_browser_state(path: &std::path::Path) -> Result<BrowserState, Box<dyn Error>> {
    match fs::read_to_string(path) {
        Ok(contents) => Ok(serde_json::from_str(&contents)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BrowserState::default()),
        Err(error) => Err(Box::new(error)),
    }
}

fn save_browser_state(path: &std::path::Path, state: &BrowserState) -> Result<(), Box<dyn Error>> {
    let temporary_path = path.with_extension("tmp");
    let contents = serde_json::to_vec_pretty(state)?;
    fs::write(&temporary_path, contents)?;
    match fs::rename(&temporary_path, path) {
        Ok(()) => Ok(()),
        Err(error) if path.exists() => {
            fs::remove_file(path)?;
            fs::rename(&temporary_path, path).map_err(|replace_error| {
                format!("Не удалось заменить файл состояния ({error}): {replace_error}").into()
            })
        }
        Err(error) => Err(Box::new(error)),
    }
}

#[cfg(test)]
fn normalize_address(input: &str) -> Result<String, String> {
    normalize_address_with_engine(input, "google")
}

fn normalize_address_with_engine(input: &str, engine: &str) -> Result<String, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Введите адрес сайта или поисковый запрос".to_owned());
    }
    if input.eq_ignore_ascii_case("about:blank") {
        return Ok("about:blank".to_owned());
    }
    if input.contains("://") {
        let url = Url::parse(input).map_err(|error| format!("Некорректный адрес: {error}"))?;
        if matches!(url.scheme(), "http" | "https") {
            return Ok(url.into());
        }
        return Err("Поддерживаются только адреса HTTP и HTTPS".to_owned());
    }
    let looks_like_host = !input.chars().any(char::is_whitespace)
        && (input.contains('.') || input.starts_with("localhost") || input.starts_with('['));
    if looks_like_host {
        let url = Url::parse(&format!("https://{input}"))
            .map_err(|error| format!("Некорректный адрес: {error}"))?;
        if url.host().is_some() {
            return Ok(url.into());
        }
    }
    Ok(search_url(engine, input))
}

fn search_url(engine: &str, query: &str) -> String {
    let base = match engine {
        "bing" => "https://www.bing.com/search",
        "duckduckgo" => "https://duckduckgo.com/",
        "brave" => "https://search.brave.com/search",
        _ => "https://www.google.com/search",
    };
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("q", query)
        .finish();
    format!("{base}?{query}")
}

fn clear_history(state: &mut BrowserState) {
    state.history.clear();
    state.searches.clear();
}

fn internal_page_for_url(url: &str) -> Option<InternalPage> {
    match url {
        HOME_URL => Some(InternalPage::Home),
        SETTINGS_URL => Some(InternalPage::Settings),
        _ => None,
    }
}

fn uses_embedded_html(url: &str) -> bool {
    internal_page_for_url(url).is_some()
}

fn is_internal_document_load(logical_url: &str, reported_url: &str) -> bool {
    uses_embedded_html(logical_url) && reported_url == "about:blank"
}

fn internal_page_for_reload(
    logical_url: &str,
    stored_internal_page: Option<InternalPage>,
) -> Option<InternalPage> {
    if logical_url == HOME_URL {
        stored_internal_page.or(Some(InternalPage::Home))
    } else {
        internal_page_for_url(logical_url)
    }
}

fn resize_direction(direction: &str) -> Option<ResizeDirection> {
    match direction {
        "east" => Some(ResizeDirection::East),
        "north" => Some(ResizeDirection::North),
        "north-east" => Some(ResizeDirection::NorthEast),
        "north-west" => Some(ResizeDirection::NorthWest),
        "south" => Some(ResizeDirection::South),
        "south-east" => Some(ResizeDirection::SouthEast),
        "south-west" => Some(ResizeDirection::SouthWest),
        "west" => Some(ResizeDirection::West),
        _ => None,
    }
}

fn resize_direction_from_message(message: &str) -> Option<ResizeDirection> {
    let value: Value = serde_json::from_str(message).ok()?;
    if value.get("action")?.as_str()? != "resize-window" {
        return None;
    }
    resize_direction(value.get("direction")?.as_str()?)
}

fn load_internal_or_web_page(page: &WebView, url: &str) -> wry::Result<()> {
    if let Some(internal_page) = internal_page_for_url(url) {
        page.load_html(internal_page_html(internal_page))
    } else {
        page.load_url(url)
    }
}

fn internal_page_html(page: InternalPage) -> &'static str {
    match page {
        InternalPage::Home => HOME_PAGE_HTML,
        InternalPage::Settings => SETTINGS_PAGE_HTML,
    }
}

fn is_restorable_url(input: &str) -> bool {
    internal_page_for_url(input).is_some()
        || Url::parse(input).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

fn search_query_from_url(input: &str) -> Option<String> {
    let url = Url::parse(input).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    let supported_search = (host == "google.com" || host.ends_with(".google.com"))
        && url.path() == "/search"
        || (host == "bing.com" || host.ends_with(".bing.com")) && url.path() == "/search"
        || host == "search.brave.com" && url.path() == "/search"
        || host == "duckduckgo.com" && url.path() == "/";
    if !supported_search {
        return None;
    }
    url.query_pairs()
        .find(|(key, _)| key == "q")
        .map(|(_, query)| query.trim().to_owned())
        .filter(|query| !query.is_empty())
}

fn is_allowed_navigation(input: &str) -> bool {
    Url::parse(input)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https" | "about" | "data" | "blob"))
}

fn is_supported_favicon_url(input: &str) -> bool {
    input
        .get(..11)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:image/"))
        || Url::parse(input).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

fn is_valid_wallpaper_source(source: &str) -> bool {
    if source.is_empty() {
        return true;
    }
    if source
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
    {
        let Some(data) = source.get(5..) else {
            return false;
        };
        let Some((metadata, payload)) = data.split_once(',') else {
            return false;
        };
        let Some(mime_type) = metadata.strip_suffix(";base64") else {
            return false;
        };
        let supported_type = mime_type
            .split_once('/')
            .is_some_and(|(media_type, subtype)| {
                media_type.eq_ignore_ascii_case("image")
                    && !subtype.is_empty()
                    && !subtype.eq_ignore_ascii_case("svg+xml")
                    && subtype.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.')
                    })
            });
        let bytes = payload.as_bytes();
        let padding_start = bytes
            .iter()
            .position(|byte| *byte == b'=')
            .unwrap_or(bytes.len());
        return supported_type
            && !payload.is_empty()
            && bytes.len() % 4 == 0
            && bytes
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'+' | b'/' | b'='))
            && bytes.len() - padding_start <= 2
            && (padding_start == bytes.len()
                || (padding_start >= bytes.len().saturating_sub(2)
                    && bytes[padding_start..].iter().all(|byte| *byte == b'=')));
    }
    Url::parse(source).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

fn js_string(value: &str) -> String {
    serde_json::to_string(value).expect("строку всегда можно представить в формате JSON")
}

fn display_address(url: &str) -> &str {
    match url {
        HOME_URL => "",
        SETTINGS_URL => "Настройки Ryo",
        _ => url,
    }
}

fn normalize_settings(mut settings: BrowserSettings) -> BrowserSettings {
    let defaults = BrowserSettings::default();
    if !matches!(settings.theme.as_str(), "system" | "light" | "dark") {
        settings.theme = defaults.theme;
    }
    if !matches!(
        settings.accent.as_str(),
        "#315fc2" | "#7456c7" | "#27815a" | "#ca6c2f" | "#c34f5e"
    ) {
        settings.accent = defaults.accent;
    }
    if !matches!(
        settings.search_engine.as_str(),
        "google" | "bing" | "duckduckgo" | "brave"
    ) {
        settings.search_engine = defaults.search_engine;
    }
    if !matches!(settings.default_zoom, 75 | 90 | 100 | 110 | 125 | 150) {
        settings.default_zoom = defaults.default_zoom;
    }
    if !matches!(
        settings.wallpaper_fit.as_str(),
        "cover" | "contain" | "stretch"
    ) {
        settings.wallpaper_fit = defaults.wallpaper_fit;
    }
    if settings.wallpaper_blur > 24 {
        settings.wallpaper_blur = defaults.wallpaper_blur;
    }
    if !is_valid_wallpaper_source(&settings.wallpaper) {
        settings.wallpaper.clear();
    }
    settings
}

fn validate_settings(settings: BrowserSettings) -> Result<BrowserSettings, String> {
    if !is_valid_wallpaper_source(&settings.wallpaper) {
        return Err("Укажите ссылку HTTP(S) или корректное локальное изображение".to_owned());
    }
    let normalized = normalize_settings(settings.clone());
    if normalized.theme != settings.theme
        || normalized.accent != settings.accent
        || normalized.search_engine != settings.search_engine
        || normalized.default_zoom != settings.default_zoom
        || normalized.wallpaper_fit != settings.wallpaper_fit
        || normalized.wallpaper_blur != settings.wallpaper_blur
    {
        return Err("Выбрано неизвестное значение настройки".to_owned());
    }
    Ok(normalized)
}

fn main() -> Result<(), Box<dyn Error>> {
    let event_loop = EventLoop::<UiEvent>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let mut browser = Browser::new(proxy);
    event_loop.run_app(&mut browser)?;
    if let Some(error) = browser.startup_error.take() {
        return Err(error.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        accelerator_action, clear_history, display_address, internal_page_for_reload,
        internal_page_html, is_allowed_navigation, is_internal_document_load, is_restorable_url,
        is_valid_wallpaper_source, load_browser_state, normalize_address,
        normalize_address_with_engine, resize_direction_from_message, save_browser_state,
        search_query_from_url, tab_index_for_shortcut, uses_embedded_html, validate_settings,
        BrowserSettings, InternalPage, ResizeDirection, HOME_URL, SETTINGS_URL,
    };
    use std::time::{SystemTime, UNIX_EPOCH};

    #[cfg(target_os = "windows")]
    #[test]
    fn loads_the_embedded_application_icon() {
        use winit::{platform::windows::IconExtWindows, window::Icon};

        assert!(Icon::from_resource(1, None).is_ok());
    }

    #[test]
    fn normalizes_web_addresses_and_searches_plain_text() {
        assert_eq!(
            normalize_address("example.org").unwrap(),
            "https://example.org/"
        );
        assert_eq!(
            normalize_address("rust browser").unwrap(),
            "https://www.google.com/search?q=rust+browser"
        );
        assert_eq!(
            normalize_address("http://localhost:8080").unwrap(),
            "http://localhost:8080/"
        );
    }

    #[test]
    fn rejects_unsupported_navigation_schemes() {
        assert!(is_allowed_navigation("https://example.com"));
        assert!(is_allowed_navigation("about:blank"));
        assert!(!is_allowed_navigation("javascript:alert(1)"));
        assert!(!is_allowed_navigation("file:///C:/Windows/win.ini"));
    }

    #[test]
    fn rejects_non_web_explicit_address_schemes() {
        assert!(normalize_address("ftp://example.com").is_err());
        assert!(normalize_address("   ").is_err());
    }

    #[test]
    fn selected_search_engine_is_used_for_plain_queries() {
        assert_eq!(
            normalize_address_with_engine("rust browser", "duckduckgo").unwrap(),
            "https://duckduckgo.com/?q=rust+browser"
        );
        assert_eq!(
            normalize_address_with_engine("rust browser", "brave").unwrap(),
            "https://search.brave.com/search?q=rust+browser"
        );
    }

    #[test]
    fn tab_shortcuts_select_positions_and_nine_selects_the_last_tab() {
        assert_eq!(tab_index_for_shortcut(4, 1), Some(0));
        assert_eq!(tab_index_for_shortcut(4, 4), Some(3));
        assert_eq!(tab_index_for_shortcut(4, 9), Some(3));
        assert_eq!(tab_index_for_shortcut(0, 9), None);
        assert_eq!(tab_index_for_shortcut(4, 5), None);
        assert_eq!(tab_index_for_shortcut(4, 0), None);
    }

    #[test]
    fn maps_supported_browser_accelerators() {
        assert_eq!(
            accelerator_action(0x54, true, false, false).as_deref(),
            Some("new-tab")
        );
        assert_eq!(
            accelerator_action(0x54, true, true, false).as_deref(),
            Some("reopen-tab")
        );
        assert_eq!(
            accelerator_action(0x39, true, false, false).as_deref(),
            Some("select-tab:9")
        );
        assert_eq!(
            accelerator_action(0x25, false, false, true).as_deref(),
            Some("back")
        );
        assert_eq!(accelerator_action(0x43, true, false, false), None);
        assert_eq!(
            accelerator_action(0xbc, true, false, false).as_deref(),
            Some("settings")
        );
    }

    #[test]
    fn keeps_the_home_page_domainless_in_the_address_bar() {
        assert_eq!(display_address("about:blank"), "");
        assert_eq!(
            display_address("https://example.com/"),
            "https://example.com/"
        );
        assert_eq!(display_address(SETTINGS_URL), "Настройки Ryo");
    }

    #[test]
    fn embedded_pages_reload_from_their_html_instead_of_about_blank() {
        assert!(uses_embedded_html(HOME_URL));
        assert!(uses_embedded_html(SETTINGS_URL));
        assert!(!uses_embedded_html("https://example.com/"));
        assert!(internal_page_html(InternalPage::Settings).contains("<title>Настройки Ryo</title>"));
        assert!(is_internal_document_load(SETTINGS_URL, "about:blank"));
        assert!(!is_internal_document_load(
            "https://example.com/",
            "about:blank"
        ));
        assert!(
            internal_page_for_reload(SETTINGS_URL, Some(InternalPage::Home))
                == Some(InternalPage::Settings)
        );
        assert!(
            internal_page_for_reload(HOME_URL, Some(InternalPage::Settings))
                == Some(InternalPage::Settings)
        );
    }

    #[test]
    fn accepts_only_known_resize_window_messages() {
        assert_eq!(
            resize_direction_from_message(r#"{"action":"resize-window","direction":"south-east"}"#),
            Some(ResizeDirection::SouthEast)
        );
        assert_eq!(
            resize_direction_from_message(r#"{"action":"resize-window","direction":"diagonal"}"#),
            None
        );
        assert_eq!(
            resize_direction_from_message(r#"{"action":"close-window"}"#),
            None
        );
    }

    #[test]
    fn extracts_only_google_search_queries() {
        assert_eq!(
            search_query_from_url("https://www.google.com/search?q=rust+browser"),
            Some("rust browser".to_owned())
        );
        assert_eq!(
            search_query_from_url(
                "https://google.com/search?q=%D0%B1%D1%80%D0%B0%D1%83%D0%B7%D0%B5%D1%80"
            ),
            Some("браузер".to_owned())
        );
        assert_eq!(
            search_query_from_url("https://www.bing.com/search?q=browser"),
            Some("browser".to_owned())
        );
        assert_eq!(
            search_query_from_url("https://duckduckgo.com/?q=fast+browser"),
            Some("fast browser".to_owned())
        );
        assert_eq!(
            search_query_from_url("https://example.com/?q=not-search"),
            None
        );
        assert_eq!(search_query_from_url("https://google.com/search?q="), None);
    }

    #[test]
    fn restores_only_web_pages_and_the_embedded_home_page() {
        assert!(is_restorable_url("about:blank"));
        assert!(is_restorable_url(SETTINGS_URL));
        assert!(is_restorable_url("https://example.com/"));
        assert!(!is_restorable_url("file:///C:/Windows/win.ini"));
        assert!(!is_restorable_url("data:text/html,hello"));
    }

    #[test]
    fn persists_tabs_history_and_searches_in_state_json() {
        let state = super::BrowserState {
            tabs: vec![super::SavedTab {
                url: "https://example.com/".to_owned(),
                title: "Example".to_owned(),
                favicon_url: "https://example.com/favicon.ico".to_owned(),
            }],
            active_tab: 0,
            recently_closed: vec!["https://rust-lang.org/".to_owned()],
            history: vec![super::HistoryEntry {
                url: "https://example.com/".to_owned(),
                title: "Example".to_owned(),
                favicon_url: "https://example.com/favicon.ico".to_owned(),
                visited_at: 42,
            }],
            searches: vec!["rust browser".to_owned()],
            settings: BrowserSettings {
                wallpaper: "https://example.com/wallpaper.jpg".to_owned(),
                ..BrowserSettings::default()
            },
        };
        let json = serde_json::to_string(&state).unwrap();
        assert_eq!(
            serde_json::from_str::<super::BrowserState>(&json).unwrap(),
            state
        );
    }

    #[test]
    fn rejects_unknown_settings() {
        let mut settings = BrowserSettings::default();
        settings.search_engine = "unknown".to_owned();
        assert!(validate_settings(settings).is_err());
    }

    #[test]
    fn validates_wallpaper_fit_and_blur_settings() {
        let mut settings = BrowserSettings::default();
        settings.wallpaper_fit = "unknown".to_owned();
        assert!(validate_settings(settings).is_err());

        let mut settings = BrowserSettings::default();
        settings.wallpaper_blur = 25;
        assert!(validate_settings(settings).is_err());
    }

    #[test]
    fn clear_history_removes_visits_and_searches() {
        let mut state = super::BrowserState {
            history: vec![super::HistoryEntry {
                url: "https://example.com/".to_owned(),
                title: "Example".to_owned(),
                favicon_url: String::new(),
                visited_at: 42,
            }],
            searches: vec!["browser".to_owned()],
            ..super::BrowserState::default()
        };
        clear_history(&mut state);
        assert!(state.history.is_empty());
        assert!(state.searches.is_empty());
    }

    #[test]
    fn cleared_history_remains_empty_after_saving_and_loading_state() {
        let path = std::env::temp_dir().join(format!(
            "ryo-state-test-{}-{}.json",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut state = super::BrowserState {
            history: vec![super::HistoryEntry {
                url: "https://example.com/".to_owned(),
                title: "Example".to_owned(),
                favicon_url: String::new(),
                visited_at: 42,
            }],
            searches: vec!["browser".to_owned()],
            ..super::BrowserState::default()
        };

        clear_history(&mut state);
        save_browser_state(&path, &state).unwrap();
        let loaded = load_browser_state(&path).unwrap();

        assert!(loaded.history.is_empty());
        assert!(loaded.searches.is_empty());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn loads_legacy_state_with_default_settings() {
        let legacy = r#"{"tabs":[{"url":"https://example.com/","title":"Example"}],"active_tab":0,"recently_closed":[],"history":[{"url":"https://example.com/","title":"Example","visited_at":42}],"searches":[]}"#;
        let state = serde_json::from_str::<super::BrowserState>(legacy).unwrap();
        assert_eq!(state.settings, BrowserSettings::default());
        assert_eq!(state.tabs[0].favicon_url, "");
        assert_eq!(state.history[0].favicon_url, "");
        assert_eq!(state.settings.wallpaper, "");
    }

    #[test]
    fn accepts_only_http_wallpaper_urls_or_supported_image_data() {
        assert!(is_valid_wallpaper_source(
            "https://example.com/wallpaper.jpg"
        ));
        assert!(is_valid_wallpaper_source("data:image/png;base64,AA=="));
        assert!(!is_valid_wallpaper_source("javascript:alert(1)"));
        assert!(!is_valid_wallpaper_source("file:///secret.png"));
        assert!(!is_valid_wallpaper_source(
            "https://user:password@example.com/wallpaper.jpg"
        ));
        assert!(!is_valid_wallpaper_source(
            "data:image/svg+xml;base64,PHN2Zz4="
        ));
        assert!(!is_valid_wallpaper_source("data:image/png;base64,A=="));
        assert!(is_valid_wallpaper_source("data:image/x-gif;base64,AA=="));
    }

    #[test]
    fn accepts_wallpaper_data_larger_than_the_previous_size_limit() {
        let payload = "A".repeat(12 * 1024 * 1024);
        let source = format!("data:image/gif;base64,{payload}");
        assert!(is_valid_wallpaper_source(&source));
    }

    #[test]
    fn accepts_only_web_and_image_data_favicon_urls() {
        assert!(super::is_supported_favicon_url(
            "https://example.com/favicon.ico"
        ));
        assert!(super::is_supported_favicon_url(
            "data:image/png;base64,AA=="
        ));
        assert!(!super::is_supported_favicon_url("javascript:alert(1)"));
        assert!(!super::is_supported_favicon_url("file:///secret.png"));
    }
}
