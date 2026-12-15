#![windows_subsystem = "windows"]

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tao::{
    dpi::LogicalSize,
    event::{Event, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    platform::windows::WindowExtWindows,
    window::{Fullscreen, Window, WindowBuilder},
};
use serde::{Deserialize, Serialize};
use wry::{
    dpi::{PhysicalPosition, PhysicalSize},
    http::{header::CONTENT_TYPE, Request, Response},
    DragDropEvent, PageLoadEvent, Rect, WebView, WebViewBuilder, WebViewBuilderExtWindows,
    WebViewExtWindows,
};
#[cfg(windows)]
use windows::core::Interface;

mod icon;
mod import;
mod update;
mod vault;

const START_URL: &str = "ari://localhost/start.html";
const SIDEBAR_URL: &str = "ari://localhost/index.html";
const MENU_URL: &str = "ari://localhost/menu.html";
const SIDEBAR_WIDTH: f64 = 290.0;
const CONTEXT_MENU_SCRIPT: &str = include_str!("../ui/context.js");
const AUTOFILL_SCRIPT: &str = include_str!("../ui/autofill.js");
const THEME_PROBE_SCRIPT: &str = include_str!("../ui/theme-probe.js");

// мягкое появление содержимого при переключении вкладки: занавес цвета
// страницы тает за 0,9 с. Цвет берём у самой страницы, поэтому вспышки нет.
const CONTENT_FADE_SCRIPT: &str = r#"
(() => {
  if (!document.documentElement) return;
  if (matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  if (document.querySelector('[data-ari-fade]')) return;
  const pick = v => v && v !== 'transparent' && v !== 'rgba(0, 0, 0, 0)' ? v : '';
  const rootStyle = getComputedStyle(document.documentElement);
  const body = document.body ? getComputedStyle(document.body) : rootStyle;
  const meta = document.querySelector('meta[name="theme-color"]');
  const color = rootStyle.getPropertyValue('--adapt-bg-top').trim()
    || pick(body.backgroundColor) || pick(rootStyle.backgroundColor)
    || (meta && meta.content ? meta.content.trim() : '') || '#f7d4ec';
  const root = document.documentElement;
  const veil = document.createElement('div');
  veil.dataset.ariFade = '';
  veil.style.cssText = 'position:fixed;inset:0;z-index:2147483647;pointer-events:none;background:' + color;
  root.append(veil);
  // класс для собственных страниц (стартовая): шар и кнопка появляются красиво
  root.classList.add('ari-enter');
  setTimeout(() => root.classList.remove('ari-enter'), 1300);
  veil.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 900, easing: 'cubic-bezier(.2, .8, .2, 1)' })
    .onfinish = () => veil.remove();
})()
"#;

// Горячие клавиши. Скрипт только распознаёт сочетание и отправляет его имя в Rust:
// что делать, решает Rust. Ctrl+колесо тоже масштабирует страницу.
const SHORTCUT_SCRIPT: &str = r#"
(() => {
  if (window.__ariKeys) return;
  window.__ariKeys = true;
  const send = message => window.ipc && window.ipc.postMessage(message);
  window.addEventListener('keydown', event => {
    const ctrl = event.ctrlKey || event.metaKey;
    const key = (event.key || '').toLowerCase();
    let name = '';
    if (ctrl && !event.altKey && !event.shiftKey && key === 't') name = 'new-tab';
    else if (ctrl && event.shiftKey && key === 't') name = 'reopen-tab';
    else if (ctrl && !event.altKey && !event.shiftKey && key === 'w') name = 'close-tab';
    else if (ctrl && key === 'tab') name = event.shiftKey ? 'prev-tab' : 'next-tab';
    else if (ctrl && !event.shiftKey && key === 'l') name = 'focus-address';
    else if (event.key === 'F5' || (ctrl && !event.shiftKey && key === 'r')) name = 'reload';
    else if (event.altKey && event.key === 'ArrowLeft') name = 'back';
    else if (event.altKey && event.key === 'ArrowRight') name = 'forward';
    else if (ctrl && key === 'd') name = 'bookmark';
    else if (ctrl && key === 'f') name = 'find';
    else if (ctrl && (key === '=' || key === '+')) name = 'zoom-in';
    else if (ctrl && key === '-') name = 'zoom-out';
    else if (ctrl && key === '0') name = 'zoom-reset';
    else if (ctrl && key === 'p') name = 'print';
    if (!name) return;
    event.preventDefault();
    send('shortcut ' + name);
  }, true);
  window.addEventListener('wheel', event => {
    if (!event.ctrlKey) return;
    event.preventDefault();
    send(event.deltaY < 0 ? 'shortcut zoom-in' : 'shortcut zoom-out');
  }, { capture: true, passive: false });
})()
"#;

// Поиск по странице: панелька внутри страницы, подсветка совпадений через
// CSS Custom Highlight API. Это отображение, состояние браузера не трогается.
const FIND_SCRIPT: &str = r#"
(() => {
  if (window.__ariFind) return;
  const MAX = 500;
  const state = { ranges: [], index: 0, query: '' };
  let bar = null, input = null, count = null;

  const style = () => {
    if (document.getElementById('ari-find-style')) return;
    const sheet = document.createElement('style');
    sheet.id = 'ari-find-style';
    sheet.textContent = `
      #ari-find {
        position: fixed; top: 10px; right: 12px; z-index: 2147483647;
        display: none; align-items: center; gap: 6px; padding: 7px 8px 7px 12px;
        border-radius: 13px; border: 1px solid transparent;
        background:
          linear-gradient(color-mix(in srgb, var(--ari-surface-solid, #fff1f8) 90%, transparent),
                          color-mix(in srgb, var(--ari-surface-solid, #fff1f8) 90%, transparent)) padding-box,
          linear-gradient(135deg, color-mix(in srgb, var(--ari-accent, #d1669a) 60%, transparent),
                          transparent 50%, color-mix(in srgb, var(--ari-brand-c, #bedfe9) 55%, transparent)) border-box;
        -webkit-backdrop-filter: blur(18px); backdrop-filter: blur(18px);
        box-shadow: 0 18px 44px rgba(20, 6, 24, .35);
        color: var(--ari-ink, #4a3348);
        font: 12.5px "Segoe UI", sans-serif;
      }
      #ari-find.open { display: flex; }
      #ari-find input {
        width: 180px; padding: 4px 2px; border: 0; outline: 0; background: transparent;
        color: inherit; font: inherit;
      }
      #ari-find .count { min-width: 54px; text-align: right; opacity: .7; font-size: 11px; }
      #ari-find button {
        display: grid; width: 24px; height: 24px; padding: 0; place-items: center;
        border: 0; border-radius: 8px; background: transparent; color: inherit;
        font: 13px "Segoe UI", sans-serif; cursor: pointer;
      }
      #ari-find button:hover { background: color-mix(in srgb, var(--ari-accent, #d1669a) 22%, transparent); }
      #ari-find button.close { font-size: 15px; }
      ::highlight(ari-find) { background: color-mix(in srgb, var(--ari-accent, #d1669a) 32%, transparent); }
      ::highlight(ari-find-current) { background: color-mix(in srgb, var(--ari-accent, #d1669a) 65%, transparent); }
    `;
    document.documentElement.append(sheet);
  };

  const paint = () => {
    if (!window.CSS || !CSS.highlights || typeof Highlight === 'undefined') return;
    CSS.highlights.set('ari-find', new Highlight(...state.ranges));
    const current = state.ranges[state.index];
    CSS.highlights.set('ari-find-current', current ? new Highlight(current) : new Highlight());
    if (current && current.startContainer.parentElement) {
      current.startContainer.parentElement.scrollIntoView({ block: 'center', inline: 'nearest' });
    }
    count.textContent = state.ranges.length
      ? (state.index + 1) + ' из ' + state.ranges.length
      : (state.query ? 'нет' : '');
  };

  const collect = () => {
    state.ranges = [];
    state.index = 0;
    const query = state.query;
    if (!query) return;
    const root = document.body || document.documentElement;
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
      acceptNode: node => {
        const el = node.parentElement;
        if (!el || el.closest('#ari-find, script, style, noscript, textarea')) return NodeFilter.FILTER_REJECT;
        if (!node.nodeValue.trim()) return NodeFilter.FILTER_REJECT;
        return NodeFilter.FILTER_ACCEPT;
      }
    });
    const lower = query.toLowerCase();
    let node;
    while ((node = walker.nextNode()) && state.ranges.length < MAX) {
      const text = node.nodeValue.toLowerCase();
      let from = 0;
      while (state.ranges.length < MAX) {
        const at = text.indexOf(lower, from);
        if (at < 0) break;
        const range = document.createRange();
        range.setStart(node, at);
        range.setEnd(node, at + query.length);
        state.ranges.push(range);
        from = at + query.length;
      }
    }
  };

  const refresh = () => {
    collect();
    paint();
  };

  const step = delta => {
    if (!state.ranges.length) return;
    state.index = (state.index + delta + state.ranges.length) % state.ranges.length;
    paint();
  };

  const close = () => {
    if (bar) bar.classList.remove('open');
    if (window.CSS && CSS.highlights) {
      CSS.highlights.delete('ari-find');
      CSS.highlights.delete('ari-find-current');
    }
  };

  const open = () => {
    style();
    if (!bar) {
      bar = document.createElement('div');
      bar.id = 'ari-find';
      bar.setAttribute('role', 'search');
      input = document.createElement('input');
      input.placeholder = 'Найти на странице';
      input.setAttribute('aria-label', 'Найти на странице');
      count = document.createElement('span');
      count.className = 'count';
      const button = (cls, label, text) => {
        const b = document.createElement('button');
        b.type = 'button';
        b.className = cls;
        b.setAttribute('aria-label', label);
        b.textContent = text;
        return b;
      };
      const prev = button('prev', 'Предыдущее совпадение', '↑');
      const next = button('next', 'Следующее совпадение', '↓');
      const done = button('close', 'Закрыть поиск', '×');
      prev.addEventListener('click', () => step(-1));
      next.addEventListener('click', () => step(1));
      done.addEventListener('click', close);
      input.addEventListener('input', () => { state.query = input.value; refresh(); });
      input.addEventListener('keydown', event => {
        if (event.key === 'Enter') { event.preventDefault(); step(event.shiftKey ? -1 : 1); }
        if (event.key === 'Escape') { event.preventDefault(); close(); }
      });
      // Esc закрывает поиск, даже если фокус ушёл из поля на страницу
      addEventListener('keydown', event => {
        if (event.key === 'Escape' && bar && bar.classList.contains('open')) {
          event.preventDefault();
          close();
        }
      }, true);
      bar.append(input, count, prev, next, done);
      document.documentElement.append(bar);
    }
    bar.classList.add('open');
    input.focus();
    input.select();
    if (state.query) refresh();
  };

  window.__ariFind = { open, close };
})()
"#;

// Комета скачивания: летит от места курсора к кнопке меню за левым краем
// страницы. Рисуется в canvas спрайтом свечения, поэтому плавно и без тормозов.
const COMET_SCRIPT: &str = r#"
(() => {
  if (window.__ariComet) return;
  let last = null;
  const track = event => {
    if (event && typeof event.clientX === 'number') last = { x: event.clientX, y: event.clientY };
  };
  addEventListener('mousemove', track, { passive: true, capture: true });
  addEventListener('mousedown', track, { passive: true, capture: true });

  const read = (name, fallback) => {
    const value = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
    return value || fallback;
  };

  // спрайт свечения: рисуется один раз, дальше только копируется
  const sprite = (size, stops) => {
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = size;
    const ctx = canvas.getContext('2d');
    const g = ctx.createRadialGradient(size / 2, size / 2, 0, size / 2, size / 2, size / 2);
    for (const [at, color] of stops) g.addColorStop(at, color);
    ctx.fillStyle = g;
    ctx.fillRect(0, 0, size, size);
    return canvas;
  };

  window.__ariComet = (sx, sy) => {
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    if (document.querySelector('[data-ari-comet]')) return;
    const start = typeof sx === 'number' && typeof sy === 'number'
      ? { x: sx, y: sy }
      : (last || { x: innerWidth / 2, y: innerHeight / 2 });
    // кнопка меню живёт в сайдбаре за левым краем страницы
    const end = { x: -30, y: 26 };
    // цвета как у авроры на главном экране: тёплый розовый → сирень → голубой
    const warm = read('--ari-accent', '#ff8ab2');
    const mid = read('--ari-brand-b', '#c8a8f0');
    const cool = read('--ari-brand-c', '#6cbceb');
    const dpr = Math.min(2, devicePixelRatio || 1);
    const canvas = document.createElement('canvas');
    canvas.dataset.ariComet = '';
    canvas.width = innerWidth * dpr;
    canvas.height = innerHeight * dpr;
    canvas.style.cssText = 'position:fixed;inset:0;width:100%;height:100%;pointer-events:none;z-index:2147483647';
    document.documentElement.append(canvas);
    const ctx = canvas.getContext('2d');
    ctx.scale(dpr, dpr);

    const headSprite = sprite(96, [[0, 'rgba(255, 255, 255, 1)'], [.18, warm], [.5, mid], [1, 'rgba(255, 255, 255, 0)']]);

    // изящная дуга: путь загибается вверх и приходит к кнопке меню
    const p1 = { x: start.x + (end.x - start.x) * .35, y: start.y - Math.max(70, Math.abs(start.y - end.y) * .35) };
    const p2 = { x: end.x + (start.x - end.x) * .15, y: end.y + (start.y - end.y) * .25 };
    const point = t => {
      const u = 1 - t;
      const a = u * u * u, b = 3 * u * u * t, c = 3 * u * t * t, d = t * t * t;
      return {
        x: a * start.x + b * p1.x + c * p2.x + d * end.x,
        y: a * start.y + b * p1.y + c * p2.y + d * end.y
      };
    };

    const duration = 1600;
    const t0 = performance.now();
    const ease = t => t < .5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2;
    // «живая» цепочка: голова ведёт, хвост отстаёт и закручивается на поворотах
    const segments = 34;
    const seg = 9;
    const chain = [];
    for (let i = 0; i <= segments; i++) chain.push({ x: start.x, y: start.y });
    let finished = 0;

    const frame = now => {
      const k = Math.min(1, (now - t0) / duration);
      const t = ease(k);
      const fadeOut = k < 1 || !finished ? 1 : Math.max(0, 1 - (now - finished) / 420);
      ctx.clearRect(0, 0, innerWidth, innerHeight);
      ctx.globalCompositeOperation = 'lighter';

      const head = point(t);
      chain[0].x += (head.x - chain[0].x) * .55;
      chain[0].y += (head.y - chain[0].y) * .55;
      for (let i = 1; i < chain.length; i++) {
        const prev = chain[i - 1], cur = chain[i];
        const dx = prev.x - cur.x, dy = prev.y - cur.y;
        const dist = Math.hypot(dx, dy) || 1;
        if (dist > seg) {
          const pull = (dist - seg) * .45 / dist;
          cur.x += dx * pull;
          cur.y += dy * pull;
        }
      }

      // точки ленты: волна по хвосту и «дышащая» толщина
      const pts = [];
      for (let i = 0; i < chain.length; i++) {
        const p = chain[i];
        const prev = chain[Math.max(0, i - 1)];
        const next = chain[Math.min(chain.length - 1, i + 1)];
        let dx = next.x - prev.x, dy = next.y - prev.y;
        const len = Math.hypot(dx, dy) || 1;
        dx /= len;
        dy /= len;
        const u = i / segments;
        const wobble = Math.sin(i * .55 - now * .006) * u * 6;
        pts.push({
          x: p.x - dy * wobble,
          y: p.y + dx * wobble,
          nx: -dy,
          ny: dx,
          w: 12 * Math.pow(1 - u, 1.4) * (1 + .18 * Math.sin(i * .7 - now * .01)) * (1 - k * .15)
        });
      }

      // сплошная лента (не точки): свечение, цветная лента, белая сердцевина
      const ribbon = (scale, alpha) => {
        ctx.beginPath();
        for (let i = 0; i < pts.length; i++) {
          const p = pts[i];
          const x = p.x + p.nx * p.w * scale, y = p.y + p.ny * p.w * scale;
          if (i) ctx.lineTo(x, y); else ctx.moveTo(x, y);
        }
        for (let i = pts.length - 1; i >= 0; i--) {
          const p = pts[i];
          ctx.lineTo(p.x - p.nx * p.w * scale, p.y - p.ny * p.w * scale);
        }
        ctx.closePath();
        const first = pts[0], last = pts[pts.length - 1];
        const grad = ctx.createLinearGradient(first.x, first.y, last.x, last.y);
        grad.addColorStop(0, warm);
        grad.addColorStop(.5, mid);
        grad.addColorStop(1, cool);
        ctx.globalAlpha = alpha * fadeOut;
        ctx.fillStyle = grad;
        ctx.fill();
      };
      ribbon(3.2, .14);
      ribbon(1.3, .4);
      ribbon(.55, .75);

      // вторая тонкая нить: своя волна, чуть позади ленты
      ctx.lineCap = 'round';
      for (let i = 2; i < pts.length - 2; i += 1) {
        const p = pts[i];
        const q = pts[i + 1];
        const u = i / segments;
        const sway = Math.sin(i * .32 - now * .009) * u * 12;
        const alpha = (1 - u) * .5 * fadeOut;
        ctx.strokeStyle = i % 4 < 2 ? mid : cool;
        ctx.globalAlpha = alpha;
        ctx.lineWidth = 1.6 * (1 - u);
        ctx.beginPath();
        ctx.moveTo(p.x + p.nx * sway, p.y + p.ny * sway);
        ctx.lineTo(q.x + q.nx * sway, q.y + q.ny * sway);
        ctx.stroke();
      }

      // голова: свечение и тонкий блик поперёк пути
      const ahead = point(Math.min(1, t + .004));
      const angle = Math.atan2(ahead.y - head.y, ahead.x - head.x);
      ctx.globalAlpha = (1 - k * .25) * fadeOut;
      ctx.drawImage(headSprite, head.x - 26, head.y - 26, 52, 52);
      ctx.save();
      ctx.translate(head.x, head.y);
      ctx.rotate(angle);
      ctx.globalAlpha = (.9 - k * .3) * fadeOut;
      ctx.drawImage(headSprite, -34, -5, 68, 10);
      ctx.restore();
      ctx.globalAlpha = fadeOut;
      ctx.fillStyle = 'rgba(255, 255, 255, .95)';
      ctx.beginPath();
      ctx.arc(head.x, head.y, 2.6, 0, Math.PI * 2);
      ctx.fill();

      if (k < 1) {
        requestAnimationFrame(frame);
      } else if (!finished) {
        finished = now;
        requestAnimationFrame(frame);
      } else if (now - finished < 420) {
        requestAnimationFrame(frame);
      } else {
        canvas.remove();
      }
    };
    requestAnimationFrame(frame);
  };
})()
"#;

// Shift зажат в момент скачивания: спросить, куда сохранить
#[cfg(windows)]
fn shift_pressed() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
    unsafe { (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 }
}

// где курсор внутри вебвью, в его координатах: оттуда летит комета
#[cfg(windows)]
fn cursor_in_webview(webview: &WebView) -> Option<(i32, i32)> {
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut point = POINT::default();
    unsafe {
        GetCursorPos(&mut point).ok()?;
        let hwnd = HWND(webview.hwnd().0 as *mut _);
        let _ = ScreenToClient(hwnd, &mut point);
    }
    Some((point.x, point.y))
}

// WebView2 отдаёт хосту событие ContainsFullScreenElementChanged, но wry его не
// перехватывает; слушаем стандартный Fullscreen API и сообщаем Rust
const FULLSCREEN_SCRIPT: &str = r#"
(() => {
  const report = () => window.ipc && window.ipc.postMessage(document.fullscreenElement ? 'fullscreen on' : 'fullscreen off');
  document.addEventListener('fullscreenchange', report);
  document.addEventListener('webkitfullscreenchange', report);
})();
"#;

// длительность перехода видео в полный экран и обратно
const FULLSCREEN_ANIM: Duration = Duration::from_millis(220);

// звуки входа и выхода: те же WAV, что в обычной ari (тема «ария»)
static OPEN_SOUND: &[u8] = include_bytes!("../sounds/open-ari.wav");
static CLOSE_SOUND: &[u8] = include_bytes!("../sounds/close-ari.wav");

// у адаптивной темы свои звуки: мягкий тёплый подъём на входе и тихое
// нисходящее эхо на выходе, без резких атак
static OPEN_SOUND_ADAPTIVE: &[u8] = include_bytes!("../sounds/open-adaptive.wav");
static CLOSE_SOUND_ADAPTIVE: &[u8] = include_bytes!("../sounds/close-adaptive.wav");
// короткий «шёпот» в момент открытия новой вкладки
static NEW_TAB_SOUND_ADAPTIVE: &[u8] = include_bytes!("../sounds/new-tab-adaptive.wav");
// «Магнит»: мягкий низкий тон при открытии и закрытии главного меню
static MENU_OPEN_SOUND: &[u8] = include_bytes!("../sounds/menu-open.wav");
static MENU_CLOSE_SOUND: &[u8] = include_bytes!("../sounds/menu-close.wav");

fn open_sound(theme: Theme) -> &'static [u8] {
    match theme {
        Theme::Adaptive => OPEN_SOUND_ADAPTIVE,
        Theme::Eco => OPEN_SOUND,
        Theme::Pastel => OPEN_SOUND,
    }
}

fn close_sound(theme: Theme) -> &'static [u8] {
    match theme {
        Theme::Adaptive => CLOSE_SOUND_ADAPTIVE,
        Theme::Eco => CLOSE_SOUND,
        Theme::Pastel => CLOSE_SOUND,
    }
}

// WAV уже в памяти, поэтому путь к файлам не нужен; ждём только на выходе,
// чтобы звук успел доиграть до конца процесса
#[cfg(windows)]
fn play_sound(data: &'static [u8], wait: bool) {
    #[link(name = "winmm")]
    extern "system" {
        fn PlaySoundW(sound: *const u8, module: isize, flags: u32) -> i32;
    }
    const SND_ASYNC: u32 = 0x0001;
    const SND_NODEFAULT: u32 = 0x0002;
    const SND_MEMORY: u32 = 0x0004;
    let flags = SND_MEMORY | SND_NODEFAULT | if wait { 0 } else { SND_ASYNC };
    unsafe {
        PlaySoundW(data.as_ptr(), 0, flags);
    }
}

#[cfg(not(windows))]
fn play_sound(_data: &'static [u8], _wait: bool) {}

#[derive(Serialize, Deserialize, Clone)]
struct Bookmark {
    title: String,
    url: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct HistoryEntry {
    title: String,
    url: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum SearchEngine {
    DuckDuckGo,
    Google,
    Yandex,
    Brave,
}

impl Default for SearchEngine {
    fn default() -> Self {
        Self::DuckDuckGo
    }
}

impl SearchEngine {
    const ALL: [Self; 4] = [Self::DuckDuckGo, Self::Google, Self::Yandex, Self::Brave];

    fn label(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Google => "Google",
            Self::Yandex => "Яндекс",
            Self::Brave => "Brave",
        }
    }

    fn query_url(self, query: &str) -> String {
        let query: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
        match self {
            Self::DuckDuckGo => format!("https://duckduckgo.com/?q={query}"),
            Self::Google => format!("https://www.google.com/search?q={query}"),
            Self::Yandex => format!("https://yandex.ru/search/?text={query}"),
            Self::Brave => format!("https://search.brave.com/search?q={query}"),
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Theme {
    Pastel,
    Adaptive,
    Eco,
}

impl Default for Theme {
    fn default() -> Self {
        Self::Pastel
    }
}

impl Theme {
    const ALL: [Self; 3] = [Self::Pastel, Self::Adaptive, Self::Eco];

    fn label(self) -> &'static str {
        match self {
            Self::Pastel => "ария",
            Self::Adaptive => "адаптивная",
            Self::Eco => "эко",
        }
    }
}

#[derive(Serialize, Clone)]
struct DownloadEntry {
    #[serde(skip)]
    url: String,
    name: String,
    path: String,
    done: bool,
    ok: bool,
}

#[derive(Serialize, Deserialize, Default)]
struct SavedState {
    #[serde(default)]
    bookmarks: Vec<Bookmark>,
    #[serde(default)]
    history: Vec<HistoryEntry>,
    #[serde(default)]
    search_engine: SearchEngine,
    #[serde(default)]
    theme: Theme,
    /// вкладки прошлой сессии: возвращаются кнопкой «Продолжить работу»
    #[serde(default)]
    session: Vec<String>,
    /// звуки открытия/закрытия и новой вкладки; по умолчанию включены
    #[serde(default = "sounds_on")]
    sounds: bool,
    /// куда скачивать; пусто = обычная папка «Загрузки»
    #[serde(default)]
    download_dir: Option<String>,
}

fn sounds_on() -> bool {
    true
}

#[derive(Serialize)]
struct EngineOption {
    id: SearchEngine,
    label: &'static str,
}

#[derive(Serialize)]
struct ThemeOption {
    id: Theme,
    label: &'static str,
}

#[derive(Serialize)]
struct MenuData<'a> {
    bookmarks: &'a [Bookmark],
    history: &'a [HistoryEntry],
    downloads: &'a [DownloadEntry],
    version: &'static str,
    search_engine: SearchEngine,
    engines: [EngineOption; 4],
    theme: Theme,
    themes: [ThemeOption; 3],
    sounds: bool,
    download_dir: String,
}

/// Портативная сборка: рядом с exe лежит ui. Иначе — запуск из проекта.
fn portable_dir() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    dir.join("ui").join("start.html").is_file().then_some(dir)
}

fn ui_dir() -> PathBuf {
    portable_dir()
        .map(|dir| dir.join("ui"))
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("ui"))
}

/// Данные: в проекте — data рядом с исходниками, в сборке — профиль
/// Windows. Обновление папки с exe не должно задевать закладки и сейф.
fn data_dir() -> PathBuf {
    if let Some(dir) = portable_dir() {
        if let Some(base) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(base).join("ari");
        }
        return dir.join("data");
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data")
}

fn state_file() -> PathBuf {
    data_dir().join("state.json")
}

fn vault_file() -> PathBuf {
    data_dir().join("vault.bin")
}

fn vault_key_file() -> PathBuf {
    data_dir().join("vault-key.bin")
}

/// Мастер первого запуска пройден: создаётся один раз при «Готово».
fn setup_file() -> PathBuf {
    data_dir().join("setup.done")
}

// DPAPI: ключ сейфа шифруется под текущего пользователя Windows, поэтому
// ari открывает сейф сам, а сам сейф по-прежнему зашифрован на диске.
#[cfg(windows)]
fn protect_key(key: &[u8]) -> Option<Vec<u8>> {
    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }
    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            data_in: *const DataBlob,
            desc: *const u16,
            entropy: *const DataBlob,
            reserved: isize,
            prompt: isize,
            flags: u32,
            data_out: *mut DataBlob,
        ) -> i32;

    }
    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(mem: isize) -> isize;
    }
    let input = DataBlob {
        cb_data: key.len() as u32,
        pb_data: key.as_ptr() as *mut u8,
    };
    let mut output = DataBlob {
        cb_data: 0,
        pb_data: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(&input, std::ptr::null(), std::ptr::null(), 0, 0, 0, &mut output)
    };
    if ok == 0 {
        return None;
    }
    let bytes =
        unsafe { std::slice::from_raw_parts(output.pb_data, output.cb_data as usize) }.to_vec();
    unsafe {
        LocalFree(output.pb_data as isize);
    }
    Some(bytes)
}

#[cfg(windows)]
fn unprotect_key(data: &[u8]) -> Option<Vec<u8>> {
    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }
    #[link(name = "crypt32")]
    extern "system" {
        fn CryptUnprotectData(
            data_in: *const DataBlob,
            desc: *mut *mut u16,
            entropy: *const DataBlob,
            reserved: isize,
            prompt: isize,
            flags: u32,
            data_out: *mut DataBlob,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(mem: isize) -> isize;
    }
    let input = DataBlob {
        cb_data: data.len() as u32,
        pb_data: data.as_ptr() as *mut u8,
    };
    let mut output = DataBlob {
        cb_data: 0,
        pb_data: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            0,
            0,
            0,
            &mut output,
        )
    };
    if ok == 0 {
        return None;
    }
    let bytes =
        unsafe { std::slice::from_raw_parts(output.pb_data, output.cb_data as usize) }.to_vec();
    unsafe {
        LocalFree(output.pb_data as isize);
    }
    Some(bytes)
}

#[cfg(not(windows))]
fn protect_key(_key: &[u8]) -> Option<Vec<u8>> {
    None
}

#[cfg(not(windows))]
fn unprotect_key(_data: &[u8]) -> Option<Vec<u8>> {
    None
}

fn save_vault_key(vault: &vault::Vault) {
    if let Some(protected) = protect_key(vault.key()) {
        // атомарно: оборванная запись не должна потерять запомненный ключ
        let path = vault_key_file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("bin.tmp");
        if std::fs::write(&tmp, protected).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// Пробует открыть сейф без мастер-пароля: ключ помнит защита Windows.
fn load_vault() -> Option<vault::Vault> {
    let data = std::fs::read(vault_key_file()).ok()?;
    let key = unprotect_key(&data)?;
    let key: [u8; 32] = key.try_into().ok()?;
    vault::Vault::unlock_with_key(&vault_file(), &key).ok()
}

/// Один раз переносит старое состояние из %APPDATA% на диск D.
fn migrate_state() {
    let target = state_file();
    if target.exists() {
        return;
    }
    let Some(old) = std::env::var_os("APPDATA")
        .map(|dir| PathBuf::from(dir).join("ari-neo").join("state.json"))
    else {
        return;
    };
    if old.exists() {
        if let Some(dir) = target.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::copy(&old, &target);
    }
}

fn load_state() -> SavedState {
    std::fs::read(state_file())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        // первый запуск: звуки по умолчанию включены, как в меню
        .unwrap_or_else(|| SavedState {
            sounds: true,
            ..SavedState::default()
        })
}

fn save_state(
    bookmarks: &[Bookmark],
    history: &[HistoryEntry],
    search_engine: SearchEngine,
    theme: Theme,
    session: &[String],
    sounds: bool,
    download_dir: Option<&str>,
) {
    let path = state_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let state = SavedState {
        bookmarks: bookmarks.to_vec(),
        history: history.to_vec(),
        search_engine,
        theme,
        session: session.to_vec(),
        sounds,
        download_dir: download_dir.map(str::to_string),
    };
    if let Ok(json) = serde_json::to_vec(&state) {
        // атомарно: при сбое посреди записи не теряются закладки и история
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() && std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

// ---- папка загрузок ----

// по умолчанию обычная папка «Загрузки»
fn default_download_dir() -> PathBuf {
    // «Загрузки» тоже могут быть перенаправлены (OneDrive): спрашиваем систему
    #[cfg(windows)]
    if let Some(dir) = icon::known_folder(&windows::Win32::UI::Shell::FOLDERID_Downloads) {
        return dir;
    }
    std::env::var_os("USERPROFILE")
        .map(|home| PathBuf::from(home).join("Downloads"))
        .unwrap_or_else(|| PathBuf::from("D:\\"))
}

fn download_dir_or_default(download_dir: &Option<String>) -> PathBuf {
    download_dir
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(default_download_dir)
}

fn download_label(download_dir: &Option<String>) -> String {
    download_dir_or_default(download_dir)
        .display()
        .to_string()
}

// WebView2 скачивает в папку профиля: ставим её у всех вкладок
#[cfg(windows)]
fn set_download_dir(webview: &WebView, dir: &Path) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_13;
    use windows::core::HSTRING;
    let Ok(core) = webview.webview().cast::<ICoreWebView2_13>() else {
        return;
    };
    let Ok(profile) = (unsafe { core.Profile() }) else {
        return;
    };
    let wide = HSTRING::from(dir.display().to_string());
    unsafe {
        let _ = profile.SetDefaultDownloadFolderPath(&wide);
    }
}

// системный выбор папки (можно и для сохранения файла под другим именем)
#[cfg(windows)]
fn pick_folder(hwnd: isize, title: &str) -> Option<PathBuf> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{SHBrowseForFolderW, SHGetPathFromIDListW, BROWSEINFOW};

    let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let info = BROWSEINFOW {
        hwndOwner: HWND(hwnd as *mut _),
        lpszTitle: PCWSTR(title.as_ptr()),
        ulFlags: 0x0040, // BIF_NEWDIALOGSTYLE
        ..Default::default()
    };
    let pidl = unsafe { SHBrowseForFolderW(&info) };
    if pidl.is_null() {
        return None;
    }
    let mut buffer = [0u16; 260];
    let ok = unsafe { SHGetPathFromIDListW(pidl, &mut buffer) };
    unsafe {
        CoTaskMemFree(Some(pidl as *const _));
    }
    if ok.as_bool() {
        let len = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
        Some(PathBuf::from(String::from_utf16_lossy(&buffer[..len])))
    } else {
        None
    }
}

// диалог «Сохранить как» для скачивания по Shift+клику
#[cfg(windows)]
fn pick_save(hwnd: isize, suggested: &Path) -> Option<PathBuf> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Controls::Dialogs::{
        GetSaveFileNameW, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };

    let name = suggested
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("файл");
    let mut buffer: Vec<u16> = name.encode_utf16().collect();
    buffer.resize(260, 0);
    let filter: Vec<u16> = "Все файлы\0*.*\0\0".encode_utf16().collect();
    let mut info = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND(hwnd as *mut _),
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if unsafe { GetSaveFileNameW(&mut info) }.as_bool() {
        let len = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
        Some(PathBuf::from(String::from_utf16_lossy(&buffer[..len])))
    } else {
        None
    }
}

// ---- браузер по умолчанию ----

#[cfg(windows)]
fn reg_string(path: &str, name: Option<&str>, data: &str) {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, REG_SZ,
    };
    let path: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut key = HKEY::default();
    let status = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()), &mut key) };
    if status != ERROR_SUCCESS {
        return;
    }
    let name: Vec<u16> = match name {
        Some(name) => name.encode_utf16().chain(std::iter::once(0)).collect(),
        None => Vec::new(),
    };
    // REG_SZ хранится в UTF-16 с завершающим нулём, а не в UTF-8
    let data: Vec<u16> = data.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes =
        unsafe { std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2) };
    unsafe {
        let _ = RegSetValueExW(
            key,
            if name.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(name.as_ptr())
            },
            None,
            REG_SZ,
            Some(bytes),
        );
        let _ = RegCloseKey(key);
    }
}

// Регистрирует ari кандидатом в браузеры и открывает выбор в настройках Windows.
// Молча назначить себя по умолчанию Windows не даёт: решение за пользователем.
#[cfg(windows)]
fn register_default_browser() {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe = exe.display().to_string();
    let client = "Software\\Clients\\StartMenuInternet\\ari";
    let capabilities = format!("{client}\\Capabilities");
    reg_string(client, None, "ari");
    reg_string(&format!("{client}\\DefaultIcon"), None, &format!("{exe},0"));
    reg_string(
        &format!("{client}\\shell\\open\\command"),
        None,
        &format!("\"{exe}\""),
    );
    reg_string(&capabilities, Some("ApplicationName"), "ari");
    reg_string(
        &capabilities,
        Some("ApplicationDescription"),
        "ari - браузер на Rust и WebView2",
    );
    reg_string(
        &capabilities,
        Some("ApplicationIcon"),
        &format!("{exe},0"),
    );
    reg_string(
        &format!("{capabilities}\\URLAssociations"),
        Some("http"),
        "ariURL",
    );
    reg_string(
        &format!("{capabilities}\\URLAssociations"),
        Some("https"),
        "ariURL",
    );
    reg_string(
        &format!("{capabilities}\\FileAssociations"),
        Some(".html"),
        "ariHTML",
    );
    reg_string(
        &format!("{capabilities}\\FileAssociations"),
        Some(".htm"),
        "ariHTML",
    );
    reg_string(
        "Software\\RegisteredApplications",
        Some("ari"),
        &capabilities,
    );
    for (prog, label) in [("ariURL", "ari URL"), ("ariHTML", "ari HTML")] {
        let base = format!("Software\\Classes\\{prog}");
        reg_string(&base, None, label);
        reg_string(
            &format!("{base}\\shell\\open\\command"),
            None,
            &format!("\"{exe}\" \"%1\""),
        );
    }
    // дальше выбор делает пользователь в настройках Windows
    let settings: Vec<u16> = "ms-settings:defaultapps"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR::null(),
            PCWSTR(settings.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

// ---- адаптивная тема ----

// стартовая страница и сайты без своего цвета получают нейтральный графит
const NEUTRAL_SITE_COLOR: &str = "#1a1a1d";

// переменные, которые Rust ставит в оболочку; при возврате к «арии» они снимаются
const THEME_VARS: [&str; 23] = [
    "--ink",
    "--ink-strong",
    "--ink-dim",
    "--ink-faint",
    "--adapt-bg-top",
    "--adapt-bg-bottom",
    "--adapt-surface",
    "--adapt-surface-2",
    "--adapt-surface-solid",
    "--adapt-border",
    "--adapt-hover",
    "--adapt-shadow",
    "--adapt-accent",
    "--adapt-accent-soft",
    "--adapt-glow",
    "--adapt-brand-a",
    "--adapt-brand-b",
    "--adapt-brand-c",
    "--adapt-on-brand",
    "--adapt-aurora-a",
    "--adapt-aurora-b",
    "--adapt-aurora-c",
    "--adapt-aurora-d",
];

fn parse_rgb(value: &str) -> Option<(u8, u8, u8)> {
    let text = value.trim();
    if text.is_empty() || text.len() > 64 {
        return None;
    }
    if let Some(hex) = text.strip_prefix('#') {
        if !matches!(hex.len(), 3 | 4 | 6 | 8) || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let digits: Vec<u8> = hex
            .chars()
            .map(|c| c.to_digit(16).map(|d| d as u8))
            .collect::<Option<Vec<_>>>()?;
        return match digits.len() {
            3 | 4 => Some((
                digits[0] * 17,
                digits[1] * 17,
                digits[2] * 17,
            )),
            6 | 8 => Some((
                digits[0] * 16 + digits[1],
                digits[2] * 16 + digits[3],
                digits[4] * 16 + digits[5],
            )),
            _ => None,
        };
    }
    let lower = text.to_ascii_lowercase();
    let inner = lower
        .strip_prefix("rgba(")
        .or_else(|| lower.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let mut parts = inner.split([',', ' ']).filter(|part| !part.is_empty());
    let r: u16 = parts.next()?.trim().parse().ok()?;
    let g: u16 = parts.next()?.trim().parse().ok()?;
    let b: u16 = parts.next()?.trim().parse().ok()?;
    if r > 255 || g > 255 || b > 255 {
        return None;
    }
    Some((r as u8, g as u8, b as u8))
}

fn rgb_to_hsl(rgb: (u8, u8, u8)) -> (f64, f64, f64) {
    let r = rgb.0 as f64 / 255.0;
    let g = rgb.1 as f64 / 255.0;
    let b = rgb.2 as f64 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let delta = max - min;
    if delta <= f64::EPSILON {
        return (0.0, 0.0, l);
    }
    let s = delta / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        ((g - b) / delta + if g < b { 6.0 } else { 0.0 }) / 6.0
    } else if max == g {
        ((b - r) / delta + 2.0) / 6.0
    } else {
        ((r - g) / delta + 4.0) / 6.0
    };
    (h * 360.0, s, l)
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (u8, u8, u8) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let h = hue(h) / 60.0;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    (
        ((r + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

fn hue(value: f64) -> f64 {
    ((value % 360.0) + 360.0) % 360.0
}

fn hsl(h: f64, s: f64, l: f64) -> String {
    format!(
        "hsl({:.1}, {:.0}%, {:.0}%)",
        hue(h),
        s.clamp(0.0, 100.0),
        l.clamp(0.0, 100.0)
    )
}

fn hsla(h: f64, s: f64, l: f64, a: f64) -> String {
    format!(
        "hsla({:.1}, {:.0}%, {:.0}%, {:.2})",
        hue(h),
        s.clamp(0.0, 100.0),
        l.clamp(0.0, 100.0),
        a.clamp(0.0, 1.0)
    )
}

struct Palette {
    light: bool,
    /// true — оболочка сливается с фоном сайта, декор выключен
    site: bool,
    vars: Vec<(&'static str, String)>,
}

// своя палитра адаптивной темы, когда сайта нет (стартовая): тёмная сливовая
// база, тёплый розовый акцент и сиренево-голубой бренд. Перелив авроры задают
// четыре похожих цвета, а не один розовый.
fn adaptive_palette() -> Palette {
    let (ar, ag, ab) = hsl_to_rgb(348.0, 0.76, 0.72);
    Palette {
        light: false,
        site: false,
        vars: vec![
            ("--ink", "#efe7f1".to_string()),
            ("--ink-strong", "#ffffff".to_string()),
            ("--ink-dim", "#c2b5c8".to_string()),
            ("--ink-faint", "#94889c".to_string()),
            ("--adapt-bg-top", hsl(318.0, 20.0, 11.0)),
            ("--adapt-bg-bottom", hsl(288.0, 18.0, 6.0)),
            ("--adapt-surface", hsla(318.0, 26.0, 16.0, 0.78)),
            ("--adapt-surface-2", hsla(318.0, 24.0, 22.0, 0.55)),
            ("--adapt-surface-solid", hsl(318.0, 22.0, 14.0)),
            ("--adapt-border", hsla(318.0, 40.0, 82.0, 0.15)),
            ("--adapt-hover", hsla(318.0, 40.0, 82.0, 0.10)),
            ("--adapt-shadow", "rgba(0, 0, 0, .45)".to_string()),
            ("--adapt-accent", hsl(348.0, 76.0, 72.0)),
            ("--adapt-accent-soft", format!("rgba({ar}, {ag}, {ab}, 0.22)")),
            ("--adapt-glow", "rgba(196, 150, 255, .30)".to_string()),
            ("--adapt-brand-a", hsl(338.0, 72.0, 70.0)),
            ("--adapt-brand-b", hsl(280.0, 60.0, 69.0)),
            ("--adapt-brand-c", hsl(225.0, 62.0, 70.0)),
            ("--adapt-on-brand", "#1b1018".to_string()),
            ("--adapt-aurora-a", "hsla(340, 80%, 65%, .50)".to_string()),
            ("--adapt-aurora-b", "hsla(20, 80%, 68%, .34)".to_string()),
            ("--adapt-aurora-c", "hsla(265, 70%, 68%, .44)".to_string()),
            ("--adapt-aurora-d", "hsla(215, 70%, 68%, .36)".to_string()),
        ],
    }
}

// «эко»: те же имена переменных, что у адаптивной, но чёрная OLED-палитра
// без цветного акцента. Нужна только для плашек внутри страниц
// (автозаполнение и контекстное меню), чтобы они не оставались розовыми.
fn eco_palette() -> Palette {
    Palette {
        light: false,
        site: false,
        vars: vec![
            ("--ink", "#d4d4d4".to_string()),
            ("--ink-strong", "#f4f4f4".to_string()),
            ("--ink-dim", "#9e9e9e".to_string()),
            ("--ink-faint", "#707070".to_string()),
            ("--adapt-bg-top", "#000000".to_string()),
            ("--adapt-surface-solid", "#000000".to_string()),
            ("--adapt-border", "rgba(255, 255, 255, .12)".to_string()),
            ("--adapt-accent", "#e6e6e6".to_string()),
            ("--adapt-accent-soft", "rgba(255, 255, 255, .10)".to_string()),
            ("--adapt-glow", "rgba(255, 255, 255, .16)".to_string()),
            ("--adapt-brand-a", "#1a1a1a".to_string()),
            ("--adapt-brand-b", "#141414".to_string()),
            ("--adapt-brand-c", "#101010".to_string()),
        ],
    }
}

// фон окна и вебвью в тон теме: при создании вкладки и загрузке страницы
// не мелькает белое полотно
const PASTEL_SHELL_BG: (u8, u8, u8, u8) = (255, 224, 236, 255);
// «эко»: чистый чёрный OLED вместо живого фона
const ECO_SHELL_BG: (u8, u8, u8, u8) = (0, 0, 0, 255);

fn theme_background(theme: Theme) -> (u8, u8, u8, u8) {
    match theme {
        Theme::Pastel => PASTEL_SHELL_BG,
        Theme::Eco => ECO_SHELL_BG,
        Theme::Adaptive => adaptive_palette()
            .vars
            .iter()
            .find(|(name, _)| *name == "--adapt-bg-top")
            .and_then(|(_, value)| parse_rgb(value))
            .map(|(r, g, b)| (r, g, b, 255))
            .unwrap_or((34, 22, 30, 255)),
    }
}

// белое полотно по умолчанию, как у обычного браузера: страницы с прозрачным
// фоном (например, согласие YouTube) рисуют тёмный текст в расчёте на белое
const WEB_BG: (u8, u8, u8, u8) = (255, 255, 255, 255);

// фон вебвью под содержимым: у своих страниц цвет темы, у сайта его цвет,
// а если страница фон не сообщила — белый по умолчанию
fn tab_background(tab: &Tab, theme: Theme) -> (u8, u8, u8, u8) {
    if is_start(&tab.url) {
        return theme_background(theme);
    }
    tab.site_color
        .as_deref()
        .and_then(parse_rgb)
        .map(|(r, g, b)| (r, g, b, 255))
        .unwrap_or(WEB_BG)
}

fn relative_luminance(rgb: (u8, u8, u8)) -> f64 {
    fn channel(value: u8) -> f64 {
        let value = value as f64 / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(rgb.0) + 0.7152 * channel(rgb.1) + 0.0722 * channel(rgb.2)
}

// тема «слияние»: фон оболочки ровно того же цвета, что у страницы.
// текст чёрный или белый, карточки нейтральные, декор выключен.
fn site_palette(color: &str) -> Option<Palette> {
    let rgb = parse_rgb(color)?;
    let light = relative_luminance(rgb) > 0.179;
    let (source_hue, saturation, _) = rgb_to_hsl(rgb);
    let colored = saturation >= 0.10;
    let exact = format!("rgb({}, {}, {})", rgb.0, rgb.1, rgb.2);

    let accent_hue = if colored { source_hue } else { 0.0 };
    let accent_sat = if colored {
        saturation.clamp(0.55, 0.92)
    } else {
        0.0
    };
    let accent_lightness = if light { 38.0 } else { 72.0 };
    let accent_rgb = hsl_to_rgb(accent_hue, accent_sat, accent_lightness / 100.0);
    let accent = hsl(accent_hue, accent_sat * 100.0, accent_lightness);

    let brand_lightness = if light {
        [30.0, 36.0, 42.0]
    } else {
        [72.0, 78.0, 84.0]
    };
    let brand = |offset: f64, lightness: f64| {
        hsl(accent_hue + offset, accent_sat * 100.0, lightness)
    };

    let (ink, ink_strong, ink_dim, ink_faint) = if light {
        (
            "rgba(0, 0, 0, .86)".to_string(),
            "#000000".to_string(),
            "rgba(0, 0, 0, .64)".to_string(),
            "rgba(0, 0, 0, .44)".to_string(),
        )
    } else {
        (
            "rgba(255, 255, 255, .90)".to_string(),
            "#ffffff".to_string(),
            "rgba(255, 255, 255, .66)".to_string(),
            "rgba(255, 255, 255, .44)".to_string(),
        )
    };

    let (surface, surface_2, surface_solid, border, hover, shadow) = if light {
        (
            "rgba(255, 255, 255, .54)".to_string(),
            "rgba(255, 255, 255, .34)".to_string(),
            "#ffffff".to_string(),
            "rgba(0, 0, 0, .15)".to_string(),
            "rgba(0, 0, 0, .07)".to_string(),
            "rgba(0, 0, 0, .14)".to_string(),
        )
    } else {
        (
            "rgba(255, 255, 255, .10)".to_string(),
            "rgba(255, 255, 255, .06)".to_string(),
            "#232327".to_string(),
            "rgba(255, 255, 255, .16)".to_string(),
            "rgba(255, 255, 255, .09)".to_string(),
            "rgba(0, 0, 0, .42)".to_string(),
        )
    };

    let (r, g, b) = accent_rgb;
    let accent_soft = format!(
        "rgba({r}, {g}, {b}, {})",
        if light { "0.14" } else { "0.20" }
    );
    let glow = format!(
        "rgba({r}, {g}, {b}, {})",
        if light { "0.22" } else { "0.26" }
    );

    // перелив авроры: похожие оттенки вокруг цвета сайта, а не один цвет
    let aurora_hue = if colored { source_hue } else { 342.0 };
    let aurora_sat = if colored {
        (saturation * 100.0).clamp(45.0, 80.0)
    } else {
        32.0
    };
    let aurora_light = if light { 62.0 } else { 60.0 };
    let aurora = |offset: f64, alpha: f64| hsla(aurora_hue + offset, aurora_sat, aurora_light, alpha);
    let (aurora_a, aurora_b, aurora_c, aurora_d) = if light {
        (
            aurora(-26.0, 0.30),
            aurora(-8.0, 0.26),
            aurora(14.0, 0.28),
            aurora(30.0, 0.24),
        )
    } else {
        (
            aurora(-26.0, 0.42),
            aurora(-8.0, 0.36),
            aurora(14.0, 0.40),
            aurora(30.0, 0.32),
        )
    };

    Some(Palette {
        light,
        site: true,
        vars: vec![
            ("--ink", ink),
            ("--ink-strong", ink_strong),
            ("--ink-dim", ink_dim),
            ("--ink-faint", ink_faint),
            ("--adapt-bg-top", exact.clone()),
            ("--adapt-bg-bottom", exact),
            ("--adapt-surface", surface),
            ("--adapt-surface-2", surface_2),
            ("--adapt-surface-solid", surface_solid),
            ("--adapt-border", border),
            ("--adapt-hover", hover),
            ("--adapt-shadow", shadow),
            ("--adapt-accent", accent),
            ("--adapt-accent-soft", accent_soft),
            ("--adapt-glow", glow),
            ("--adapt-brand-a", brand(-12.0, brand_lightness[0])),
            ("--adapt-brand-b", brand(0.0, brand_lightness[1])),
            ("--adapt-brand-c", brand(12.0, brand_lightness[2])),
            (
                "--adapt-on-brand",
                if light { "#ffffff" } else { "#101014" }.to_string(),
            ),
            ("--adapt-aurora-a", aurora_a),
            ("--adapt-aurora-b", aurora_b),
            ("--adapt-aurora-c", aurora_c),
            ("--adapt-aurora-d", aurora_d),
        ],
    })
}

fn theme_script(theme: Theme, palette: Option<&Palette>, aurora: bool) -> String {
    let mut js =
        String::from("(() => { const r = document.documentElement; const s = r.style; for (const n of [");
    for (index, name) in THEME_VARS.iter().enumerate() {
        if index > 0 {
            js.push_str(", ");
        }
        js.push_str(&serde_json::to_string(name).unwrap_or_default());
    }
    js.push_str("]) s.removeProperty(n); ");
    match (theme, palette) {
        (Theme::Adaptive, Some(palette)) => {
            js.push_str("r.dataset.theme = 'adaptive'; ");
            js.push_str(&format!(
                "r.toggleAttribute('data-adaptive-site', {}); ",
                palette.site
            ));
            js.push_str(&format!(
                "r.toggleAttribute('data-adaptive-light', {}); ",
                palette.light
            ));
            js.push_str(&format!(
                "r.toggleAttribute('data-adaptive-aurora', {}); ",
                aurora
            ));
            for (name, value) in &palette.vars {
                let name = serde_json::to_string(name).unwrap_or_default();
                let value = serde_json::to_string(value).unwrap_or_default();
                js.push_str(&format!("s.setProperty({name}, {value}); "));
            }
        }
        (Theme::Eco, _) => {
            js.push_str(
                "r.dataset.theme = 'eco'; r.removeAttribute('data-adaptive-site'); r.removeAttribute('data-adaptive-light'); r.removeAttribute('data-adaptive-aurora'); ",
            );
        }
        _ => {
            js.push_str(
                "r.dataset.theme = 'pastel'; r.removeAttribute('data-adaptive-site'); r.removeAttribute('data-adaptive-light'); r.removeAttribute('data-adaptive-aurora'); ",
            );
        }
    }
    js.push_str("})()");
    js
}

fn apply_shell_theme(
    sidebar: &WebView,
    menu: &WebView,
    theme: Theme,
    color: Option<&str>,
    site: bool,
) -> Option<Palette> {
    let palette = match theme {
        Theme::Adaptive if site => site_palette(color.unwrap_or(NEUTRAL_SITE_COLOR)),
        Theme::Adaptive => Some(adaptive_palette()),
        Theme::Eco => Some(eco_palette()),
        Theme::Pastel => None,
    };
    // при открытом сайте аврора остаётся только в меню
    let sidebar_script = theme_script(theme, palette.as_ref(), !site);
    let menu_script = theme_script(theme, palette.as_ref(), true);
    let _ = sidebar.evaluate_script(&sidebar_script);
    let _ = menu.evaluate_script(&menu_script);
    palette
}

// Страница не видит CSS оболочки, а её элементы (мини-шар автозаполнения,
// контекстное меню) должны совпадать с темой: отдаём палитру переменными.
fn page_theme_script(palette: Option<&Palette>) -> String {
    let value = |name: &str, fallback: &str| {
        palette
            .and_then(|palette| palette.vars.iter().find(|(var, _)| *var == name))
            .map(|(_, value)| value.clone())
            .unwrap_or_else(|| fallback.to_string())
    };
    let pairs = [
        ("--ari-bg-top", value("--adapt-bg-top", "#f7d4ec")),
        ("--ari-surface-solid", value("--adapt-surface-solid", "#fff1f8")),
        ("--ari-accent", value("--adapt-accent", "#d1669a")),
        (
            "--ari-accent-soft",
            value("--adapt-accent-soft", "rgba(209, 102, 154, .14)"),
        ),
        ("--ari-brand-a", value("--adapt-brand-a", "#f6c8de")),
        ("--ari-brand-b", value("--adapt-brand-b", "#c8b2d7")),
        ("--ari-brand-c", value("--adapt-brand-c", "#bedfe9")),
        ("--ari-glow", value("--adapt-glow", "rgba(255, 206, 234, .5)")),
        ("--ari-border", value("--adapt-border", "rgba(90, 50, 90, .12)")),
        ("--ari-ink", value("--ink", "#5a4058")),
        ("--ari-ink-strong", value("--ink-strong", "#3f2a43")),
        ("--ari-ink-dim", value("--ink-dim", "#7d607a")),
    ];
    let mut js = String::from(
        "(() => { const r = document.documentElement; if (!r) return; const s = r.style; ",
    );
    for (name, value) in pairs {
        js.push_str(&format!(
            "s.setProperty({}, {}); ",
            serde_json::to_string(name).unwrap_or_default(),
            serde_json::to_string(&value).unwrap_or_default()
        ));
    }
    js.push_str(&format!(
        "s.setProperty('--ari-chip-base', 'color-mix(in srgb, {} 26%, #fff)'); ",
        value("--adapt-brand-b", "#f4c9e3")
    ));
    for (name, value) in [
        ("--ari-chip-a", value("--adapt-brand-a", "#ff8ab2")),
        ("--ari-chip-c", value("--adapt-brand-c", "#6cbceb")),
        ("--ari-chip-accent", value("--adapt-accent", "#ffa876")),
    ] {
        js.push_str(&format!(
            "s.setProperty({}, {}); ",
            serde_json::to_string(name).unwrap_or_default(),
            serde_json::to_string(&value).unwrap_or_default()
        ));
    }
    js.push_str("})()");
    js
}

fn apply_start_theme(tab: &Tab, theme: Theme) {
    if !is_start(&tab.url) {
        return;
    }
    let palette = if theme == Theme::Adaptive {
        Some(adaptive_palette())
    } else {
        None
    };
    let _ = tab
        .webview
        .evaluate_script(&theme_script(theme, palette.as_ref(), true));
}

fn apply_update_ui(
    webview: &WebView,
    update: &Option<update::Update>,
    updating: bool,
    error: bool,
) {
    let info = serde_json::json!({
        "available": update.is_some(),
        "version": update.as_ref().map(|u| u.version.as_str()).unwrap_or(""),
        "busy": updating,
        "error": error,
    });
    let _ = webview.evaluate_script(&format!("window.ariUpdate && window.ariUpdate({info})"));
}

fn sync_update_ui(
    tabs: &[Tab],
    spare: Option<&WebView>,
    update: &Option<update::Update>,
    updating: bool,
    error: bool,
) {
    for tab in tabs.iter().filter(|tab| is_start(&tab.url)) {
        apply_update_ui(&tab.webview, update, updating, error);
    }
    if let Some(webview) = spare {
        apply_update_ui(webview, update, updating, error);
    }
}

fn refresh_theme(sidebar: &WebView, menu: &WebView, theme: Theme, tabs: &[Tab], active: usize) {
    for tab in tabs {
        let _ = tab.webview.set_background_color(tab_background(tab, theme));
    }
    let active_tab = tabs.get(active);
    let site = active_tab.is_some_and(|tab| !is_start(&tab.url));
    let color = active_tab.and_then(|tab| tab.site_color.as_deref());
    let palette = apply_shell_theme(sidebar, menu, theme, color, site);
    if let Some(tab) = active_tab {
        apply_start_theme(tab, theme);
        // значку в странице (автозаполнение) тоже нужны цвета темы
        if !is_start(&tab.url) {
            let _ = tab.webview.evaluate_script(&page_theme_script(palette.as_ref()));
        }
    }
}

// ---- логотип темы ----

// у каждой темы свой шар: пастельный у «арии», розово-сиренево-голубой
// у адаптива. Цвета адаптива повторяют палитру шара из ui/adaptive.css,
// чтобы шар в интерфейсе и значок окна не расходились
fn icon_colors(theme: Theme) -> [icon::Rgb; 3] {
    let rgb = |c: (u8, u8, u8)| icon::Rgb(c.0, c.1, c.2);
    match theme {
        Theme::Pastel => [
            rgb((255, 128, 178)),
            rgb((255, 176, 126)),
            rgb((108, 188, 235)),
        ],
        Theme::Adaptive => [
            rgb(hsl_to_rgb(338.0, 0.72, 0.70)),
            rgb(hsl_to_rgb(280.0, 0.60, 0.69)),
            rgb(hsl_to_rgb(225.0, 0.62, 0.70)),
        ],
        Theme::Eco => [
            rgb((230, 230, 230)),
            rgb((170, 170, 170)),
            rgb((110, 110, 110)),
        ],
    }
}

// иконка окна и панели задач + .ico для ярлыков «Пуска» и рабочего стола
fn sync_app_icon(window: &Window, theme: Theme, current: &mut Option<icon::WindowIcon>) {
    let logo = match theme {
        Theme::Eco => icon::Logo::Eco,
        _ => icon::Logo::Orb(icon_colors(theme)),
    };
    icon::apply_window_icon(window.hwnd(), logo, current);
    let name = match theme {
        Theme::Pastel => "ari-pastel.ico",
        Theme::Adaptive => "ari-adaptive.ico",
        // новое имя при смене рисунка: Explorer не берёт старую иконку из кэша
        Theme::Eco => "ari-eco-pearl2.ico",
    };
    let path = data_dir().join("icons").join(name);
    if icon::write_ico(&path, logo).is_ok() {
        if let Ok(exe) = std::env::current_exe() {
            let _ = icon::update_shortcuts(&exe, &path);
        }
    }
}

fn remember(history: &mut Vec<HistoryEntry>, title: &str, url: &str) {
    if is_start(url) {
        return;
    }
    if let Some(first) = history.first_mut() {
        if first.url == url {
            first.title = title.to_string();
            return;
        }
    }
    history.retain(|entry| entry.url != url);
    history.insert(
        0,
        HistoryEntry {
            title: title.to_string(),
            url: url.to_string(),
        },
    );
    history.truncate(100);
}

#[cfg(windows)]
fn raise_webview(webview: &WebView) {
    #[link(name = "user32")]
    extern "system" {
        fn SetWindowPos(
            hwnd: isize,
            insert_after: isize,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
    }
    const HWND_TOP: isize = 0;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOACTIVATE: u32 = 0x0010;
    let hwnd = webview.hwnd().0 as isize;
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

#[derive(Debug)]
enum UserEvent {
    Minimize,
    Maximize,
    Close,
    Drag,
    Ready,
    FocusAddress,
    Navigate(String),
    NewTab,
    ResumeSession,
    Shortcut(String),
    AudioState(usize, bool),
    MuteTab(usize),
    SwitchTab(usize),
    CloseTab(usize),
    Back,
    Forward,
    Reload,
    ToggleMenu,
    CloseMenu,
    MenuReady,
    AddBookmark,
    RemoveBookmark(usize),
    OpenBookmark(usize),
    OpenHistory(usize),
    ClearHistory,
    ClearDownloads,
    SetSearchEngine(SearchEngine),
    SetTheme(Theme),
    SetupDone,
    SetSounds(bool),
    PickDownloadDir,
    SetDefaultBrowser,
    SiteColor(usize, String),
    DownloadStarted(String, String, bool),
    DownloadCompleted(String, Option<String>, bool),
    Loaded(usize, String),
    Loading(usize, bool),
    Title(usize, String),
    NewWindow(String),
    Fullscreen(usize, bool),
    SidebarLoaded,
    VaultUnlock(String),
    VaultCreate(String),
    VaultLock,
    VaultAdd(String),
    VaultRemove(u64),
    VaultCopy(u64, bool),
    VaultReveal(u64),
    VaultImport(Vec<PathBuf>),
    VaultRemember,
    VaultForget,
    Autofill(usize),
    AutofillPick(usize, u64, bool),
    Remember(String),
    UpdateAvailable(update::Update),
    UpdateStart,
    UpdateReady(Result<PathBuf, String>),
}

struct Tab {
    id: usize,
    webview: WebView,
    url: String,
    title: String,
    // цвет страницы, который сообщил датчик; у стартовой и чужих вкладок пусто
    site_color: Option<String>,
    // масштаб страницы, 1.0 = 100%
    zoom: f64,
    // вкладка играет звук / беззвучна
    playing: bool,
    muted: bool,
    // идёт загрузка страницы: перелив под адресной строкой
    loading: bool,
}

impl Tab {
    fn new(id: usize, webview: WebView, url: String) -> Self {
        Tab {
            id,
            webview,
            title: title_for(&url),
            url,
            site_color: None,
            zoom: 1.0,
            playing: false,
            muted: false,
            loading: false,
        }
    }
}

// плавный переход границ вебвью при входе в полноэкранное видео и выходе из него
struct BoundsAnim {
    tab_id: usize,
    from: (f64, f64, f64, f64),
    to: (f64, f64, f64, f64),
    started: Instant,
    entering: bool,
}

impl BoundsAnim {
    // ease-out cubic: быстрый старт и мягкое завершение
    fn sample(&self, now: Instant) -> ((f64, f64, f64, f64), bool) {
        let t = ((now - self.started).as_secs_f64() / FULLSCREEN_ANIM.as_secs_f64()).min(1.0);
        let e = 1.0 - (1.0 - t).powi(3);
        let mix = |a: f64, b: f64| a + (b - a) * e;
        (
            (
                mix(self.from.0, self.to.0),
                mix(self.from.1, self.to.1),
                mix(self.from.2, self.to.2),
                mix(self.from.3, self.to.3),
            ),
            t >= 1.0,
        )
    }
}

fn empty(status: u16) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(status)
        .body(Cow::Borrowed(&[][..]))
        .unwrap()
}

fn ui_response(root: &Path, path: &str) -> Response<Cow<'static, [u8]>> {
    let relative = if path == "/" {
        "index.html"
    } else {
        path.trim_start_matches('/')
    };
    if relative.split(['/', '\\']).any(|part| part == "..") {
        return empty(403);
    }
    // Только файлы внутри папки интерфейса: join с абсолютным путём
    // ("C:\..." или "\Windows\...") иначе ушёл бы мимо неё.
    let Ok(root) = root.canonicalize() else {
        return empty(500);
    };
    let Ok(file) = root.join(relative).canonicalize() else {
        return empty(404);
    };
    if !file.starts_with(&root) {
        return empty(403);
    }
    let content = match std::fs::read(&file) {
        Ok(content) => content,
        Err(_) => return empty(404),
    };
    let mime = match file.extension().and_then(|ext| ext.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css",
        Some("js") => "text/javascript",
        Some("png") => "image/png",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    };
    Response::builder()
        .header(CONTENT_TYPE, mime)
        // интерфейс читается с диска: кеш не должен показывать старую версию
        .header("Cache-Control", "no-store")
        .body(Cow::Owned(content))
        .unwrap()
}

fn make_protocol(
    root: PathBuf,
) -> impl Fn(&str, Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> + Send + Sync + 'static {
    move |_id, request| ui_response(&root, request.uri().path())
}

fn is_start(url: &str) -> bool {
    // только наша стартовая, а не любой сайт, у которого путь кончается
    // на /start.html: иначе чужая страница считалась бы своей
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    if parsed.path() != "/start.html" {
        return false;
    }
    match parsed.host_str() {
        Some("ari.localhost") => true,
        Some("localhost") => parsed.scheme() == "ari",
        _ => false,
    }
}

// вкладки прошлой сессии для кнопки «Продолжить работу»: только сайты,
// без служебных страниц, не больше пятидесяти
fn session_urls(tabs: &[Tab]) -> Vec<String> {
    tabs.iter()
        .filter(|tab| !is_start(&tab.url))
        .map(|tab| tab.url.clone())
        .take(50)
        .collect()
}

fn title_for(url: &str) -> String {
    if is_start(url) {
        return "Новая вкладка".into();
    }
    url::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(|host| host.trim_start_matches("www.").to_string()))
        .filter(|host| !host.is_empty())
        .unwrap_or_else(|| "Страница".into())
}

fn to_url(input: &str, search_engine: SearchEngine) -> String {
    let input = input.trim();
    if input.is_empty() {
        return START_URL.into();
    }
    // внутренние страницы живут на http://ari.localhost, схему ari:// WebView2 не навигирует
    if let Some(rest) = input.strip_prefix("ari://localhost") {
        return format!("http://ari.localhost{rest}");
    }
    let lower = input.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("ari://") {
        return input.into();
    }
    if !input.chars().any(char::is_whitespace) && input.contains('.') {
        return format!("https://{input}");
    }
    search_engine.query_url(input)
}

fn physical_rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        position: PhysicalPosition::new(x, y).into(),
        size: PhysicalSize::new(width.max(1.0), height.max(1.0)).into(),
    }
}

fn sidebar_width(window: &Window) -> f64 {
    (SIDEBAR_WIDTH * window.scale_factor()).round()
}

fn content_bounds(window: &Window) -> Rect {
    let size = window.inner_size();
    let x = sidebar_width(window);
    physical_rect(x, 0.0, (size.width as f64 - x).max(1.0), size.height as f64)
}

// меню занимает всю высоту контента: никакой полоски вкладки сверху,
// чтобы его вид не зависел от открытой страницы
const MENU_TOP_GAP: f64 = 0.0;

fn menu_bounds(window: &Window) -> Rect {
    let size = window.inner_size();
    let x = sidebar_width(window);
    let top = (MENU_TOP_GAP * window.scale_factor()).round();
    physical_rect(
        x,
        top,
        (size.width as f64 - x).max(1.0),
        (size.height as f64 - top).max(1.0),
    )
}

fn layout(window: &Window, sidebar: &WebView, menu: &WebView, tab: Option<&Tab>) {
    let size = window.inner_size();
    let x = sidebar_width(window);
    let _ = sidebar.set_bounds(physical_rect(0.0, 0.0, x, size.height as f64));
    let _ = menu.set_bounds(menu_bounds(window));
    if let Some(tab) = tab {
        let _ = tab.webview.set_bounds(content_bounds(window));
    }
}

#[derive(Serialize)]
struct SidebarTab<'a> {
    title: &'a str,
    url: &'a str,
    playing: bool,
    muted: bool,
}

// замок для https, предупреждение для http, ничего для своих страниц
fn security_of(url: &str) -> &'static str {
    if is_start(url) {
        "internal"
    } else if url.starts_with("https://") {
        "secure"
    } else {
        "insecure"
    }
}

fn sync_sidebar(sidebar: &WebView, tabs: &[Tab], active: usize, bookmarks: &[Bookmark]) {
    let data: Vec<SidebarTab> = tabs
        .iter()
        .map(|tab| SidebarTab {
            title: &tab.title,
            url: &tab.url,
            playing: tab.playing,
            muted: tab.muted,
        })
        .collect();
    let security = tabs
        .get(active)
        .map(|tab| security_of(&tab.url))
        .unwrap_or("internal");
    let zoom = tabs
        .get(active)
        .map(|tab| (tab.zoom * 100.0).round() as i64)
        .unwrap_or(100);
    // перелив под строкой поиска горит только у активной вкладки и только пока она грузится
    let loading = tabs.get(active).is_some_and(|tab| tab.loading);
    let _ = sidebar.evaluate_script(&format!(
        "window.ari && window.ari.setLoading({loading})"
    ));
    if let Ok(data) = serde_json::to_string(&data) {
        let _ = sidebar.evaluate_script(&format!(
            "window.ari && window.ari.renderTabs({data}, {active}, '{security}', {zoom})"
        ));
    }
    let address = tabs
        .get(active)
        .map(|tab| if is_start(&tab.url) { "" } else { tab.url.as_str() })
        .unwrap_or("");
    if let Ok(address) = serde_json::to_string(address) {
        let _ = sidebar.evaluate_script(&format!(
            "window.ari && window.ari.setAddress({address})"
        ));
    }
    if let Ok(bookmarks) = serde_json::to_string(bookmarks) {
        let _ = sidebar.evaluate_script(&format!(
            "window.ari && window.ari.renderBookmarks({bookmarks})"
        ));
    }
}

fn sync_menu(
    menu: &WebView,
    bookmarks: &[Bookmark],
    history: &[HistoryEntry],
    downloads: &[DownloadEntry],
    search_engine: SearchEngine,
    theme: Theme,
    sounds: bool,
    download_dir: &str,
) {
    let data = MenuData {
        bookmarks,
        history,
        downloads,
        version: env!("CARGO_PKG_VERSION"),
        search_engine,
        engines: SearchEngine::ALL.map(|id| EngineOption {
            id,
            label: id.label(),
        }),
        theme,
        themes: Theme::ALL.map(|id| ThemeOption {
            id,
            label: id.label(),
        }),
        sounds,
        download_dir: download_dir.to_string(),
    };
    if let Ok(json) = serde_json::to_string(&data) {
        let _ = menu.evaluate_script(&format!("window.ari && window.ari.renderData({json})"));
    }
}

// отключаем встроенный менеджер паролей и автозаполнение WebView2:
// у ari свои сейф и плашка у поля пароля
#[cfg(windows)]
fn quiet_webview(webview: &WebView) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings4;
    use windows_core::Interface;

    let controller = webview.controller();
    let Ok(core) = (unsafe { controller.CoreWebView2() }) else {
        return;
    };
    let Ok(settings) = (unsafe { core.Settings() }) else {
        return;
    };
    let Ok(settings) = settings.cast::<ICoreWebView2Settings4>() else {
        return;
    };
    unsafe {
        let _ = settings.SetIsPasswordAutosaveEnabled(false);
        let _ = settings.SetIsGeneralAutofillEnabled(false);
    }
}

#[cfg(not(windows))]
fn quiet_webview(_webview: &WebView) {}

// запись из сейфа подходит домену, если совпадает с ним или с его поддоменом
fn site_matches(site: &str, host: &str) -> bool {
    let host = host.trim().to_lowercase();
    let site = site.trim().to_lowercase();
    // запись могли сохранить ссылкой или с портом: сравниваем только домен
    let site = site.split("://").last().unwrap_or(&site);
    let site = site.split(['/', '?', '#']).next().unwrap_or(site);
    let site = site.strip_prefix("www.").unwrap_or(site);
    let site = match site.rsplit_once(':') {
        Some((before, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => before,
        _ => site,
    };
    !site.is_empty() && (host == site || host.ends_with(&format!(".{site}")))
}

fn sync_vault(menu: &WebView, vault: Option<&vault::Vault>, notice: Option<&str>) {
    // сами пароли наружу не отдаём: только метаданные записей
    #[derive(Serialize)]
    struct EntryView<'a> {
        id: u64,
        site: &'a str,
        login: &'a str,
        note: &'a str,
    }
    #[derive(Serialize)]
    struct VaultView<'a> {
        exists: bool,
        unlocked: bool,
        remembered: bool,
        entries: Vec<EntryView<'a>>,
        notice: Option<&'a str>,
    }
    let entries = vault
        .map(|vault| {
            vault
                .entries()
                .iter()
                .map(|entry| EntryView {
                    id: entry.id,
                    site: &entry.site,
                    login: &entry.login,
                    note: &entry.note,
                })
                .collect()
        })
        .unwrap_or_default();
    let view = VaultView {
        exists: vault::exists(&vault_file()),
        unlocked: vault.is_some(),
        remembered: vault_key_file().exists(),
        entries,
        notice,
    };
    if let Ok(json) = serde_json::to_string(&view) {
        let _ = menu.evaluate_script(&format!("window.ari && window.ari.vaultData({json})"));
    }
}

#[cfg(windows)]
fn copy_to_clipboard(text: &str) {
    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(owner: isize) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, data: isize) -> isize;
        fn CloseClipboard() -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> isize;
        fn GlobalLock(mem: isize) -> *mut u16;
        fn GlobalUnlock(mem: isize) -> i32;
    }
    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(0) == 0 {
            return;
        }
        EmptyClipboard();
        let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
        if mem != 0 {
            let ptr = GlobalLock(mem);
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                GlobalUnlock(mem);
                SetClipboardData(CF_UNICODETEXT, mem);
            }
        }
        CloseClipboard();
    }
}

#[cfg(not(windows))]
fn copy_to_clipboard(_text: &str) {}

fn import_firefox(vault: &mut vault::Vault, paths: &[PathBuf]) -> String {
    use zeroize::Zeroize;

    let mut imported = 0usize;
    let mut skipped = 0usize;
    for path in paths {
        let is_csv = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("csv"))
            .unwrap_or(false);
        if !is_csv {
            continue;
        }
        let Ok(mut bytes) = std::fs::read(path) else {
            continue;
        };
        let mut text = String::from_utf8_lossy(&bytes).to_string();
        bytes.zeroize();
        for mut item in import::parse_firefox_csv(&text) {
            if vault.has(&item.site, &item.login) {
                skipped += 1;
            } else if vault.add(&item.site, &item.login, &item.password, "").is_ok() {
                imported += 1;
            } else {
                skipped += 1;
            }
            item.password.zeroize();
        }
        text.zeroize();
    }
    if imported == 0 && skipped == 0 {
        "не нашёл CSV с паролями".to_string()
    } else {
        format!("импортировано {imported}, пропущено {skipped}")
    }
}

fn set_menu(show: bool, menu: &WebView, sidebar: &WebView, tab: Option<&Tab>) {
    let _ = menu.set_visible(show);
    if !show {
        // увести скрытое меню за экран: остаточный кадр скрытого вебвью
        // (DirectComposition иногда его держит) не должен проступать
        // поверх страницы; перед показом границы ставятся заново
        let _ = menu.set_bounds(physical_rect(-20000.0, 0.0, 100.0, 100.0));
    }
    let _ = sidebar.evaluate_script(&format!(
        "window.ari && window.ari.setMenuOpen({show})"
    ));
    if show {
        // главный экран и сайт появляются по-разному
        let mode = if tab.map(|tab| is_start(&tab.url)).unwrap_or(false) {
            "start"
        } else {
            "page"
        };
        let _ = menu.evaluate_script(&format!("window.ari && window.ari.show('{mode}')"));
        let _ = menu.focus();
    } else if let Some(tab) = tab {
        let _ = tab.webview.focus();
    }
}

fn focus_address(sidebar: &WebView) {
    let _ = sidebar.focus();
    let _ = sidebar.evaluate_script("document.querySelector('#address input')?.focus()");
}

fn activate(window: &Window, tabs: &[Tab], active: &mut usize, index: usize, theme: Theme) {
    if index >= tabs.len() {
        return;
    }
    *active = index;
    for (i, tab) in tabs.iter().enumerate() {
        if i == index {
            let _ = tab.webview.set_bounds(content_bounds(window));
            let _ = tab.webview.set_visible(true);
            let _ = tab.webview.focus();
            // «эко» без анимаций: никакого занавеса и вспышек цвета
            if theme != Theme::Eco {
                let _ = tab.webview.evaluate_script(CONTENT_FADE_SCRIPT);
            }
        } else {
            let _ = tab.webview.set_visible(false);
        }
    }
}

fn theme_from(name: &str) -> Theme {
    match name.trim() {
        "adaptive" => Theme::Adaptive,
        "eco" => Theme::Eco,
        _ => Theme::Pastel,
    }
}

fn engine_from(name: &str) -> SearchEngine {
    match name.trim() {
        "google" => SearchEngine::Google,
        "yandex" => SearchEngine::Yandex,
        "brave" => SearchEngine::Brave,
        _ => SearchEngine::DuckDuckGo,
    }
}

fn content_action(body: &str) -> Option<UserEvent> {
    if let Some(url) = body.strip_prefix("ctx-open ") {
        return Some(UserEvent::Navigate(url.trim().to_string()));
    }
    if let Some(url) = body.strip_prefix("ctx-new-tab ") {
        return Some(UserEvent::NewWindow(url.trim().to_string()));
    }
    // мастер первого запуска: тема и поиск применяются сразу, как в меню
    if let Some(name) = body.strip_prefix("setup-theme ") {
        return Some(UserEvent::SetTheme(theme_from(name)));
    }
    if let Some(name) = body.strip_prefix("setup-engine ") {
        return Some(UserEvent::SetSearchEngine(engine_from(name)));
    }
    match body {
        "focus-address" => Some(UserEvent::FocusAddress),
        "install-update" => Some(UserEvent::UpdateStart),
        "resume-session" => Some(UserEvent::ResumeSession),
        "set-default-browser" => Some(UserEvent::SetDefaultBrowser),
        "setup-done" => Some(UserEvent::SetupDone),
        "ctx-back" => Some(UserEvent::Back),
        "ctx-forward" => Some(UserEvent::Forward),
        "ctx-reload" => Some(UserEvent::Reload),
        _ => None,
    }
}

// звук вкладки: WebView2 сообщает, играет ли страница, Rust обновляет значок.
// Подписка одна и живёт вместе с вкладкой: обработчик webview2-com можно
// вызывать повторно, поэтому переподписываться из него нельзя (иначе
// обработчики копятся и каждое событие звука множится).
#[cfg(windows)]
fn watch_audio(
    core: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2,
    proxy: EventLoopProxy<UserEvent>,
    id: usize,
) {
    use webview2_com::IsDocumentPlayingAudioChangedEventHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
    let Ok(core8) = core.cast::<ICoreWebView2_8>() else {
        return;
    };
    let handler = IsDocumentPlayingAudioChangedEventHandler::create(Box::new(
        move |sender, _args| {
            if let Some(sender) = sender {
                if let Ok(core) = sender.cast::<ICoreWebView2_8>() {
                    let mut playing = windows::core::BOOL::default();
                    unsafe {
                        let _ = core.IsDocumentPlayingAudio(&mut playing);
                    }
                    let _ = proxy.send_event(UserEvent::AudioState(id, playing.as_bool()));
                }
            }
            Ok(())
        },
    ));
    let mut token = 0i64;
    unsafe {
        let _ = core8.add_IsDocumentPlayingAudioChanged(&handler, &mut token);
    }
}

fn create_tab(
    window: &Window,
    proxy: EventLoopProxy<UserEvent>,
    root: &Path,
    id: usize,
    url: &str,
    bounds: Rect,
    visible: bool,
    background: (u8, u8, u8, u8),
) -> wry::Result<WebView> {
    let load_proxy = proxy.clone();
    let window_proxy = proxy.clone();
    let ipc_proxy = proxy.clone();
    let ipc_id = id;
    let start_proxy = proxy.clone();
    #[cfg(windows)]
    let audio_proxy = proxy.clone();
    let done_proxy = proxy;
    let webview = WebViewBuilder::new()
        .with_custom_protocol("ari".into(), make_protocol(root.to_path_buf()))
        .with_bounds(bounds)
        .with_visible(visible)
        // фон в тон теме: пока страница не отрисовалась, не мелькает белое
        .with_background_color(background)
        .with_url(url)
        .with_initialization_script(CONTEXT_MENU_SCRIPT)
        .with_initialization_script(FULLSCREEN_SCRIPT)
        .with_initialization_script(AUTOFILL_SCRIPT)
        .with_initialization_script(THEME_PROBE_SCRIPT)
        .with_initialization_script(SHORTCUT_SCRIPT)
        .with_initialization_script(FIND_SCRIPT)
        .with_initialization_script(COMET_SCRIPT)
        .with_default_context_menus(false)
        .with_download_started_handler(move |url, path| {
            #[cfg(windows)]
            let ask = shift_pressed();
            #[cfg(not(windows))]
            let ask = false;
            let _ = start_proxy.send_event(UserEvent::DownloadStarted(
                url,
                path.to_string_lossy().into_owned(),
                ask,
            ));
            true
        })
        .with_download_completed_handler(move |url, path, success| {
            let _ = done_proxy.send_event(UserEvent::DownloadCompleted(
                url,
                path.map(|path| path.to_string_lossy().into_owned()),
                success,
            ));
        })
        .with_on_page_load_handler(move |event, url| {
            let _ = load_proxy.send_event(match event {
                PageLoadEvent::Started => UserEvent::Loading(id, true),
                _ => UserEvent::Loaded(id, url),
            });
        })
        .with_new_window_req_handler(move |url, _features| {
            let _ = window_proxy.send_event(UserEvent::NewWindow(url));
            wry::NewWindowResponse::Deny
        })
        .with_ipc_handler(move |request: Request<String>| {
            let body = request.body().as_str();
            if let Some(name) = body.strip_prefix("shortcut ") {
                let _ = ipc_proxy.send_event(UserEvent::Shortcut(name.trim().to_string()));
                return;
            }
            if body == "fullscreen on" || body == "fullscreen off" {
                let _ = ipc_proxy.send_event(UserEvent::Fullscreen(ipc_id, body == "fullscreen on"));
                return;
            }
            if body == "autofill" {
                let _ = ipc_proxy.send_event(UserEvent::Autofill(ipc_id));
                return;
            }
            if let Some(color) = body.strip_prefix("site-color ") {
                let _ = ipc_proxy.send_event(UserEvent::SiteColor(
                    ipc_id,
                    color.trim().to_string(),
                ));
                return;
            }
            if let Some(json) = body.strip_prefix("remember ") {
                let _ = ipc_proxy.send_event(UserEvent::Remember(json.to_string()));
                return;
            }
            if let Some(rest) = body.strip_prefix("autofill-pick ") {
                let mut parts = rest.split_whitespace();
                if let (Some(id), Some(kind)) = (parts.next(), parts.next()) {
                    if let Ok(id) = id.parse::<u64>() {
                        let _ = ipc_proxy.send_event(UserEvent::AutofillPick(
                            ipc_id,
                            id,
                            kind == "password",
                        ));
                    }
                }
                return;
            }
            if let Some(event) = content_action(body) {
                let _ = ipc_proxy.send_event(event);
            }
        })
        .build_as_child(window)?;
    #[cfg(windows)]
    watch_audio(&webview.webview(), audio_proxy, id);
    quiet_webview(&webview);
    Ok(webview)
}

/// Удаление из «Приложения»: убираем только файлы установки.
/// Закладки, история и пароли в %LOCALAPPDATA%\ari остаются на месте.
#[cfg(windows)]
fn uninstall() {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;

    let Ok(exe) = std::env::current_exe() else { return };
    let Some(dir) = exe.parent().map(Path::to_path_buf) else { return };
    let _ = std::process::Command::new("reg.exe")
        .args(["delete", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\ari", "/f"])
        .creation_flags(NO_WINDOW)
        .status();
    let _ = std::fs::remove_dir_all(dir.join("ui"));
    let _ = std::fs::remove_dir_all(dir.join("ari.exe.WebView2")); // старые установки
    // exe и dll заняты, пока ari работает: доудаляем из временного .cmd уже
    // после выхода; rmdir уберёт папку, только если не осталось чужих файлов
    let d = dir.display();
    let bat = std::env::temp_dir().join(format!("ari-uninstall-{}.cmd", std::process::id()));
    let script = format!(
        "@echo off\r\nset /a tries=0\r\n:wait\r\n\
         del /f /q \"{d}\\ari.exe\" \"{d}\\WebView2Loader.dll\" 2>nul\r\n\
         if not exist \"{d}\\ari.exe\" goto done\r\nset /a tries+=1\r\n\
         if %tries% lss 60 (ping -n 2 127.0.0.1 >nul & goto wait)\r\n\
         :done\r\nrmdir \"{d}\" 2>nul\r\ndel \"%~f0\"\r\n",
        d = d
    );
    if std::fs::write(&bat, script).is_ok() {
        let _ = std::process::Command::new("cmd.exe")
            .args(["/c", &bat.display().to_string()])
            .creation_flags(NO_WINDOW)
            .spawn();
    }
}

fn main() -> wry::Result<()> {
    if std::env::args().any(|arg| arg == "--uninstall") {
        #[cfg(windows)]
        uninstall();
        return Ok(());
    }
    // профиль WebView2 (куки, кэш) — рядом с данными, а не в папке установки:
    // иначе ari не запустится из Program Files и останется мусор после удаления
    std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", data_dir().join("webview"));
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let window = WindowBuilder::new()
        .with_title("ari")
        .with_decorations(false)
        .with_inner_size(LogicalSize::new(1280.0, 800.0))
        .with_min_inner_size(LogicalSize::new(900.0, 560.0))
        // фон окна в тон теме: при ресайзе не мелькает чёрное
        .with_background_color(PASTEL_SHELL_BG)
        // окно показывается, когда интерфейс отрисован: без розовой вспышки
        .with_visible(false)
        .build(&event_loop)
        .unwrap();

    let proxy = event_loop.create_proxy();
    migrate_state();
    let welcome = std::env::args().any(|arg| arg == "--welcome");
    // старые установки уже настроены: для них мастер не показываем
    if state_file().exists() && !setup_file().exists() {
        let _ = std::fs::write(setup_file(), b"1");
    }
    let first_run = welcome || !setup_file().exists();
    let SavedState {
        mut bookmarks,
        mut history,
        mut search_engine,
        mut theme,
        mut session,
        mut sounds,
        mut download_dir,
    } = load_state();
    // мастер оформлен в адаптивной палитре, поэтому и окно встречает его так же
    if first_run {
        theme = Theme::Adaptive;
    }
    let mut setup_done = !first_run;
    let mut window_icon: Option<icon::WindowIcon> = None;
    sync_app_icon(&window, theme, &mut window_icon);
    let mut downloads: Vec<DownloadEntry> = Vec::new();
    let ipc_proxy = proxy.clone();
    let sidebar_handler = move |request: Request<String>| {
        let body = request.body().as_str();
        if let Some(name) = body.strip_prefix("shortcut ") {
            let _ = ipc_proxy.send_event(UserEvent::Shortcut(name.trim().to_string()));
            return;
        }
        let event = if let Some(input) = body.strip_prefix("navigate ") {
            UserEvent::Navigate(input.trim().to_string())
        } else if let Some(index) = body.strip_prefix("switch-tab ") {
            match index.trim().parse() {
                Ok(index) => UserEvent::SwitchTab(index),
                Err(_) => return,
            }
        } else if let Some(index) = body.strip_prefix("close-tab ") {
            match index.trim().parse() {
                Ok(index) => UserEvent::CloseTab(index),
                Err(_) => return,
            }
        } else if let Some(index) = body.strip_prefix("mute-tab ") {
            match index.trim().parse() {
                Ok(index) => UserEvent::MuteTab(index),
                Err(_) => return,
            }
        } else if let Some(index) = body.strip_prefix("open-bookmark ") {
            match index.trim().parse() {
                Ok(index) => UserEvent::OpenBookmark(index),
                Err(_) => return,
            }
        } else if let Some(index) = body.strip_prefix("remove-bookmark ") {
            match index.trim().parse() {
                Ok(index) => UserEvent::RemoveBookmark(index),
                Err(_) => return,
            }
        } else if let Some(index) = body.strip_prefix("open-history ") {
            match index.trim().parse() {
                Ok(index) => UserEvent::OpenHistory(index),
                Err(_) => return,
            }
        } else if let Some(url) = body.strip_prefix("ctx-open ") {
            UserEvent::Navigate(url.trim().to_string())
        } else if let Some(url) = body.strip_prefix("ctx-new-tab ") {
            UserEvent::NewWindow(url.trim().to_string())
        } else {
            match body {
                "new-tab" => UserEvent::NewTab,
                "back" | "ctx-back" => UserEvent::Back,
                "forward" | "ctx-forward" => UserEvent::Forward,
                "reload" | "ctx-reload" => UserEvent::Reload,
                "ready" => UserEvent::Ready,
                "minimize" => UserEvent::Minimize,
                "maximize" => UserEvent::Maximize,
                "close" => UserEvent::Close,
                "drag" => UserEvent::Drag,
                "toggle-menu" => UserEvent::ToggleMenu,
                "close-menu" => UserEvent::CloseMenu,
                "add-bookmark" => UserEvent::AddBookmark,
                "clear-history" => UserEvent::ClearHistory,
                "clear-downloads" => UserEvent::ClearDownloads,
                _ => return,
            }
        };
        let _ = ipc_proxy.send_event(event);
    };

    let menu_proxy = proxy.clone();
    let menu_handler = move |request: Request<String>| {
        let body = request.body().as_str();
        if let Some(name) = body.strip_prefix("shortcut ") {
            let _ = menu_proxy.send_event(UserEvent::Shortcut(name.trim().to_string()));
            return;
        }
        let event = if let Some(index) = body.strip_prefix("open-bookmark ") {
            match index.trim().parse() {
                Ok(index) => UserEvent::OpenBookmark(index),
                Err(_) => return,
            }
        } else if let Some(index) = body.strip_prefix("remove-bookmark ") {
            match index.trim().parse() {
                Ok(index) => UserEvent::RemoveBookmark(index),
                Err(_) => return,
            }
        } else if let Some(index) = body.strip_prefix("open-history ") {
            match index.trim().parse() {
                Ok(index) => UserEvent::OpenHistory(index),
                Err(_) => return,
            }
        } else if let Some(theme) = body.strip_prefix("set-theme ") {
            UserEvent::SetTheme(theme_from(theme))
        } else if let Some(value) = body.strip_prefix("set-sounds ") {
            UserEvent::SetSounds(value.trim() == "on")
        } else if body == "pick-download-dir" {
            UserEvent::PickDownloadDir
        } else if body == "set-default-browser" {
            UserEvent::SetDefaultBrowser
        } else if let Some(engine) = body.strip_prefix("set-search-engine ") {
            UserEvent::SetSearchEngine(engine_from(engine))
        } else if let Some(path) = body.strip_prefix("vault-import-path ") {
            UserEvent::VaultImport(vec![PathBuf::from(path.trim())])
        } else if let Some(master) = body.strip_prefix("vault-unlock ") {
            UserEvent::VaultUnlock(master.to_string())
        } else if let Some(master) = body.strip_prefix("vault-create ") {
            UserEvent::VaultCreate(master.to_string())
        } else if let Some(json) = body.strip_prefix("vault-add ") {
            UserEvent::VaultAdd(json.to_string())
        } else if let Some(rest) = body.strip_prefix("vault-remove ") {
            match rest.trim().parse() {
                Ok(id) => UserEvent::VaultRemove(id),
                Err(_) => return,
            }
        } else if let Some(rest) = body.strip_prefix("vault-copy-login ") {
            match rest.trim().parse() {
                Ok(id) => UserEvent::VaultCopy(id, false),
                Err(_) => return,
            }
        } else if let Some(rest) = body.strip_prefix("vault-copy-password ") {
            match rest.trim().parse() {
                Ok(id) => UserEvent::VaultCopy(id, true),
                Err(_) => return,
            }
        } else if let Some(rest) = body.strip_prefix("vault-reveal ") {
            match rest.trim().parse() {
                Ok(id) => UserEvent::VaultReveal(id),
                Err(_) => return,
            }
        } else {
            match body {
                "ready" => UserEvent::MenuReady,
                "vault-lock" => UserEvent::VaultLock,
                "vault-remember" => UserEvent::VaultRemember,
                "vault-forget" => UserEvent::VaultForget,
                "close-menu" => UserEvent::CloseMenu,
                "add-bookmark" => UserEvent::AddBookmark,
                "clear-history" => UserEvent::ClearHistory,
                "clear-downloads" => UserEvent::ClearDownloads,
                _ => return,
            }
        };
        let _ = menu_proxy.send_event(event);
    };

    let root = ui_dir();
    let size = window.inner_size();
    let sidebar_px = sidebar_width(&window);

    // запуск из системы как браузер по умолчанию: открываем переданную ссылку
    // или файл (.html/.htm приходят путём, а не ссылкой)
    let launch_url = std::env::args().skip(1).find_map(|arg| {
        if arg.starts_with("http://") || arg.starts_with("https://") || arg.starts_with("file://") {
            return Some(arg);
        }
        let path = Path::new(&arg);
        if path.is_absolute() && path.is_file() {
            return url::Url::from_file_path(path)
                .ok()
                .map(|url| url.to_string());
        }
        None
    });
    let first_url = launch_url.as_deref().unwrap_or(START_URL);
    let first = create_tab(
        &window,
        proxy.clone(),
        &root,
        0,
        first_url,
        content_bounds(&window),
        true,
        if is_start(first_url) {
            theme_background(theme)
        } else {
            WEB_BG
        },
    )?;
    let mut tabs = vec![Tab::new(0, first, first_url.into())];
    #[cfg(windows)]
    set_download_dir(
        &tabs[0].webview,
        &download_dir_or_default(&download_dir),
    );
    let mut active = 0usize;
    let mut next_id = 1usize;
    // закрытые вкладки для Ctrl+Shift+T
    let mut closed_tabs: Vec<String> = Vec::new();
    // скачивания по Shift+клику: ждут переноса в выбранное место
    let mut pending_saves: Vec<(String, PathBuf)> = Vec::new();
    // последняя комета (когда, откуда) и её повтор в новой вкладке
    let mut last_comet: Option<(Instant, i32, i32)> = None;
    let mut replay_comet: Option<(i32, i32)> = None;
    let mut pending_update: Option<update::Update> = None;
    let mut updating = false;
    let mut update_error = false;

    // Заготовка следующей вкладки: стартовая страница уже загружена и отрисована,
    // поэтому новая вкладка открывается сразу готовой, без пустого экрана.
    let spare_id = next_id;
    next_id += 1;
    let mut spare: Option<(usize, WebView)> = create_tab(
        &window,
        proxy.clone(),
        &root,
        spare_id,
        START_URL,
        content_bounds(&window),
        false,
        theme_background(theme),
    )
    .ok()
    .map(|webview| (spare_id, webview));

    // взять готовую стартовую вкладку или создать новую, если заготовки нет
    macro_rules! take_start_tab {
        () => {{
            match spare.take() {
                Some((id, webview)) => {
                    let _ = webview.set_bounds(content_bounds(&window));
                    let _ = webview.set_background_color(theme_background(theme));
                    Some((id, webview))
                }
                None => {
                    let id = next_id;
                    next_id += 1;
                    create_tab(
                        &window,
                        proxy.clone(),
                        &root,
                        id,
                        START_URL,
                        content_bounds(&window),
                        false,
                        theme_background(theme),
                    )
                    .ok()
                    .map(|webview| (id, webview))
                }
            }
        }};
    }

    // подготовить заготовку для следующей вкладки
    macro_rules! make_spare {
        () => {{
            let id = next_id;
            next_id += 1;
            if let Ok(webview) = create_tab(
                &window,
                proxy.clone(),
                &root,
                id,
                START_URL,
                content_bounds(&window),
                false,
                theme_background(theme),
            ) {
                apply_update_ui(&webview, &pending_update, updating, update_error);
                spare = Some((id, webview));
            }
        }};
    }

    let sidebar_load_proxy = proxy.clone();
    let sidebar = WebViewBuilder::new()
        .with_custom_protocol("ari".into(), make_protocol(root.clone()))
        .with_bounds(physical_rect(0.0, 0.0, sidebar_px, size.height as f64))
        .with_url(SIDEBAR_URL)
        .with_ipc_handler(sidebar_handler)
        .with_initialization_script(CONTEXT_MENU_SCRIPT)
        .with_initialization_script(SHORTCUT_SCRIPT)
        .with_default_context_menus(false)
        .with_on_page_load_handler(move |event, _url| {
            if matches!(event, PageLoadEvent::Finished) {
                let _ = sidebar_load_proxy.send_event(UserEvent::SidebarLoaded);
            }
        })
        // подсказки автозаполнения поверх адресной строки не нужны
        .with_general_autofill_enabled(false)
        .with_accept_first_mouse(true)
        .build_as_child(&window)?;
    quiet_webview(&sidebar);

    let drop_proxy = proxy.clone();
    let menu = WebViewBuilder::new()
        .with_custom_protocol("ari".into(), make_protocol(root.clone()))
        .with_bounds(menu_bounds(&window))
        .with_visible(false)
        .with_url(MENU_URL)
        .with_ipc_handler(menu_handler)
        .with_initialization_script(SHORTCUT_SCRIPT)
        .with_default_context_menus(false)
        // CSV из Firefox можно просто перетащить в окно меню
        .with_drag_drop_handler(move |event| {
            if let DragDropEvent::Drop { paths, .. } = event {
                let _ = drop_proxy.send_event(UserEvent::VaultImport(paths));
            }
            true
        })
        .build_as_child(&window)?;
    quiet_webview(&menu);

    let mut menu_open = false;
    // отпертый сейф паролей: живёт в памяти, пока приложение открыто
    let mut vault: Option<vault::Vault> = load_vault();

    macro_rules! close_menu {
        () => {
            if menu_open {
                menu_open = false;
                if sounds && theme != Theme::Eco {
                    play_sound(MENU_CLOSE_SOUND, false);
                }
                set_menu(false, &menu, &sidebar, tabs.get(active));
            }
        };
    }

    // состояние полноэкранного видео
    let mut fs_tab: Option<usize> = None;
    let mut fs_pending: Option<bool> = None;
    let mut fs_anim: Option<BoundsAnim> = None;
    let mut fs_start = (0.0, 0.0, 0.0, 0.0);
    let mut fs_window_changed = false;
    // окно свёрнуто: вебвью спрятаны, чтобы WebView2 не потерял поверхность
    let mut window_hidden = false;
    // приложение закрывается: звук выхода играет один раз
    let mut closing = false;
    // окно стартует невидимым: показываем его, когда интерфейс отрисован
    let mut window_shown = false;
    let mut sidebar_loaded = false;
    let mut first_tab_loaded = false;
    let mut show_scheduled = false;
    let mut show_at = Instant::now() + Duration::from_millis(1500);

    if portable_dir().is_some() {
        let update_check_proxy = proxy.clone();
        std::thread::spawn(move || {
            if let Some(found) = update::check() {
                let _ = update_check_proxy.send_event(UserEvent::UpdateAvailable(found));
            }
        });
    }

    // вход/выход из полноэкранного видео: вебвью плавно переезжает между
    // областью контента и всем окном, сайдбар прячется/показывается
    macro_rules! start_fs_anim {
        ($entering:expr) => {{
            let entering = $entering;
            let size = window.inner_size();
            let x = sidebar_width(&window);
            let _ = sidebar.set_bounds(physical_rect(0.0, 0.0, x, size.height as f64));
            let _ = menu.set_visible(false);
            let (from, to) = if entering {
                if let Some(tab) = tabs.get(active) {
                    raise_webview(&tab.webview);
                }
                (
                    fs_start,
                    (0.0, 0.0, size.width as f64, size.height as f64),
                )
            } else {
                let _ = sidebar.set_visible(true);
                (
                    (0.0, 0.0, size.width as f64, size.height as f64),
                    (
                        x,
                        0.0,
                        (size.width as f64 - x).max(1.0),
                        size.height as f64,
                    ),
                )
            };
            if let Some(tab) = tabs.get(active) {
                let _ = tab
                    .webview
                    .set_bounds(physical_rect(from.0, from.1, from.2, from.3));
                fs_anim = Some(BoundsAnim {
                    tab_id: tab.id,
                    from,
                    to,
                    started: Instant::now(),
                    entering,
                });
            }
        }};
    }

    event_loop.run(move |event, _, control_flow| {
        // показываем окно только с готовым интерфейсом (или по таймауту,
        // если страница почему-то не загрузилась) — не мелькает розовая заливка
        if !window_shown {
            if !show_scheduled && sidebar_loaded && first_tab_loaded {
                // даём браузеру нарисовать первый кадр, но не ждём дольше таймаута
                show_scheduled = true;
                show_at = show_at.min(Instant::now() + Duration::from_millis(150));
            }
            if Instant::now() >= show_at {
                window_shown = true;
                window.set_visible(true);
                window.set_focus();
                if sounds && theme != Theme::Eco {
                    play_sound(open_sound(theme), false);
                }
            }
        }

        // пока идёт анимация полноэкранного видео, тикаем каждые 16 мс
        *control_flow = if fs_anim.is_some() {
            ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(16))
        } else if !window_shown {
            ControlFlow::WaitUntil(show_at)
        } else {
            ControlFlow::Wait
        };

        match event {
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                if let Some(anim) = fs_anim.as_ref() {
                    let now = Instant::now();
                    let (rect, done) = anim.sample(now);
                    let tab_id = anim.tab_id;
                    let entering = anim.entering;
                    if let Some(tab) = tabs.iter().find(|tab| tab.id == tab_id) {
                        let _ = tab
                            .webview
                            .set_bounds(physical_rect(rect.0, rect.1, rect.2, rect.3));
                    }
                    if done {
                        fs_anim = None;
                        if entering {
                            let _ = sidebar.set_visible(false);
                            let _ = menu.set_visible(false);
                        } else {
                            layout(&window, &sidebar, &menu, tabs.get(active));
                            if let Some(tab) = tabs.get(active) {
                                let _ = tab.webview.focus();
                            }
                        }
                    } else {
                        // следующий тик запланирован в начале обработки события
                    }
                }
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if !closing {
                    closing = true;
                    // запоминаем вкладки для «Продолжить работу» (если есть сайты)
                    let urls = session_urls(&tabs);
                    if !urls.is_empty() {
                        session = urls;
                    }
                    save_state(&bookmarks, &history, search_engine, theme, &session, sounds, download_dir.as_deref());
                    window.set_visible(false);
                    if sounds && theme != Theme::Eco {
                        play_sound(close_sound(theme), true);
                    }
                }
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent {
                event: WindowEvent::Resized(size),
                ..
            } => {
                if size.width == 0 || size.height == 0 {
                    // окно свернули: WebView2 выбрасывает поверхность, поэтому
                    // прячем контроллеры, иначе при восстановлении будет чёрный экран
                    if !window_hidden {
                        window_hidden = true;
                        for tab in &tabs {
                            let _ = tab.webview.set_visible(false);
                        }
                        let _ = sidebar.set_visible(false);
                        let _ = menu.set_visible(false);
                    }
                } else if window_hidden {
                    window_hidden = false;
                    if let Some(tab) = tabs.get(active) {
                        let _ = tab.webview.set_visible(true);
                        let _ = tab.webview.focus();
                    }
                    let _ = menu.set_visible(menu_open);
                    // полноэкранное видео само восстановит границы вкладки
                    if fs_tab.is_none() {
                        let _ = sidebar.set_visible(true);
                        layout(&window, &sidebar, &menu, tabs.get(active));
                    }
                } else if let Some(entering) = fs_pending.take() {
                    // окно только что изменило размер из-за полноэкранного видео
                    start_fs_anim!(entering);
                    // первый кадр анимации; дальше тики планирует верх цикла
                    *control_flow =
                        ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(16));
                } else if fs_tab.is_none() && fs_anim.is_none() {
                    layout(&window, &sidebar, &menu, tabs.get(active));
                }
            }
            Event::WindowEvent {
                event: WindowEvent::ScaleFactorChanged { .. },
                ..
            } => {
                // Сменился масштаб экрана или окно перенесли на другой монитор:
                // вебвью живут в физических пикселях, их надо пересчитать.
                // Если окно развёрнуто, tao его не ресайзит и Resized не придёт.
                if fs_tab.is_none() && fs_anim.is_none() {
                    layout(&window, &sidebar, &menu, tabs.get(active));
                }
            }
            Event::UserEvent(UserEvent::Minimize) => window.set_minimized(true),
            Event::UserEvent(UserEvent::Maximize) => {
                window.set_maximized(!window.is_maximized());
            }
            Event::UserEvent(UserEvent::Drag) => {
                let _ = window.drag_window();
            }
            Event::UserEvent(UserEvent::Close) => {
                if !closing {
                    closing = true;
                    let urls = session_urls(&tabs);
                    if !urls.is_empty() {
                        session = urls;
                    }
                    save_state(&bookmarks, &history, search_engine, theme, &session, sounds, download_dir.as_deref());
                    window.set_visible(false);
                    if sounds && theme != Theme::Eco {
                        play_sound(close_sound(theme), true);
                    }
                }
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::Ready) => {
                sync_sidebar(&sidebar, &tabs, active, &bookmarks);
                refresh_theme(&sidebar, &menu, theme, &tabs, active);
                let _ = sidebar.evaluate_script(&format!(
                    "window.ari && window.ari.setMenuOpen({menu_open})"
                ));
            }
            Event::UserEvent(UserEvent::MenuReady) => {
                sync_menu(&menu, &bookmarks, &history, &downloads, search_engine, theme, sounds, &download_label(&download_dir));
                sync_vault(&menu, vault.as_ref(), None);
                refresh_theme(&sidebar, &menu, theme, &tabs, active);
            }
            Event::UserEvent(UserEvent::VaultUnlock(master)) => match vault::Vault::unlock(&vault_file(), &master) {
                Ok(unlocked) => {
                    save_vault_key(&unlocked);
                    vault = Some(unlocked);
                    sync_vault(&menu, vault.as_ref(), Some("сейф открыт"));
                }
                Err(err) => sync_vault(&menu, vault.as_ref(), Some(&err)),
            },
            Event::UserEvent(UserEvent::VaultCreate(master)) => match vault::Vault::create(&vault_file(), &master) {
                Ok(created) => {
                    save_vault_key(&created);
                    vault = Some(created);
                    sync_vault(&menu, vault.as_ref(), Some("сейф создан"));
                }
                Err(err) => sync_vault(&menu, vault.as_ref(), Some(&err)),
            },
            Event::UserEvent(UserEvent::VaultLock) => {
                vault = None;
                let _ = std::fs::remove_file(vault_key_file());
                sync_vault(&menu, None, Some("сейф заблокирован"));
            }
            Event::UserEvent(UserEvent::VaultRemember) => {
                if let Some(unlocked) = vault.as_ref() {
                    save_vault_key(unlocked);
                }
                sync_vault(&menu, vault.as_ref(), Some("вход без пароля включён"));
            }
            Event::UserEvent(UserEvent::VaultForget) => {
                let _ = std::fs::remove_file(vault_key_file());
                sync_vault(&menu, vault.as_ref(), Some("пароль снова спросят при запуске"));
            }
            Event::UserEvent(UserEvent::VaultAdd(json)) => {
                #[derive(Deserialize)]
                struct NewEntry {
                    site: String,
                    #[serde(default)]
                    login: String,
                    #[serde(default)]
                    password: String,
                    #[serde(default)]
                    note: String,
                }
                let notice = match (vault.as_mut(), serde_json::from_str::<NewEntry>(&json)) {
                    (Some(unlocked), Ok(entry)) => match unlocked.add(
                        &entry.site,
                        &entry.login,
                        &entry.password,
                        &entry.note,
                    ) {
                        Ok(_) => "запись сохранена".to_string(),
                        Err(err) => err,
                    },
                    (Some(_), Err(_)) => "не понял запись".to_string(),
                    (None, _) => "сейф закрыт".to_string(),
                };
                sync_vault(&menu, vault.as_ref(), Some(&notice));
            }
            Event::UserEvent(UserEvent::VaultRemove(id)) => {
                let mut notice = "сейф закрыт";
                if let Some(unlocked) = vault.as_mut() {
                    notice = match unlocked.remove(id) {
                        Ok(true) => "запись удалена",
                        Ok(false) => "запись не найдена",
                        Err(_) => "не удалось удалить",
                    };
                }
                sync_vault(&menu, vault.as_ref(), Some(notice));
            }
            Event::UserEvent(UserEvent::VaultCopy(id, password)) => {
                if let Some(entry) = vault.as_ref().and_then(|unlocked| unlocked.entry(id)) {
                    copy_to_clipboard(if password { &entry.password } else { &entry.login });
                    sync_vault(
                        &menu,
                        vault.as_ref(),
                        Some(if password { "пароль скопирован" } else { "логин скопирован" }),
                    );
                }
            }
            Event::UserEvent(UserEvent::VaultImport(paths)) => {
                let notice = match vault.as_mut() {
                    Some(unlocked) => import_firefox(unlocked, &paths),
                    None => "сначала откройте сейф".to_string(),
                };
                sync_vault(&menu, vault.as_ref(), Some(&notice));
            }
            Event::UserEvent(UserEvent::Remember(json)) => {
                #[derive(Deserialize)]
                struct Remembered {
                    #[serde(default)]
                    login: String,
                    #[serde(default)]
                    password: String,
                }
                let mut notice = "сейф заперт".to_string();
                if let (Some(unlocked), Ok(data)) =
                    (vault.as_mut(), serde_json::from_str::<Remembered>(&json))
                {
                    let host = tabs
                        .get(active)
                        .and_then(|tab| url::Url::parse(&tab.url).ok())
                        .and_then(|parsed| parsed.host_str().map(str::to_string));
                    match host {
                        Some(_) if data.password.is_empty() => notice = "пустой пароль".into(),
                        Some(host) if unlocked.has(&host, &data.login) => {
                            notice = "уже сохранён".into()
                        }
                        Some(host) => match unlocked.add(&host, &data.login, &data.password, "") {
                            Ok(_) => notice = "пароль сохранён".into(),
                            Err(err) => notice = err,
                        },
                        None => notice = "нет домена".into(),
                    }
                }
                sync_vault(&menu, vault.as_ref(), Some(&notice));
            }
            Event::UserEvent(UserEvent::Autofill(id)) => {
                let Some(tab) = tabs.iter().find(|tab| tab.id == id) else {
                    return;
                };
                if vault.is_none() {
                    // отпирать нечем: сразу показываем раздел «Пароли»
                    menu_open = true;
                    if sounds && theme != Theme::Eco {
                        play_sound(MENU_OPEN_SOUND, false);
                    }
                    sync_menu(&menu, &bookmarks, &history, &downloads, search_engine, theme, sounds, &download_label(&download_dir));
                    sync_vault(&menu, None, None);
                    let _ = menu.set_bounds(menu_bounds(&window));
                    set_menu(true, &menu, &sidebar, tabs.get(active));
                    raise_webview(&menu);
                    let _ = menu.focus();
                    let _ = menu.evaluate_script("window.ari && window.ari.openVault()");
                }
                let host = url::Url::parse(&tab.url)
                    .ok()
                    .and_then(|parsed| parsed.host_str().map(str::to_lowercase));
                #[derive(Serialize)]
                struct Choice<'a> {
                    id: u64,
                    site: &'a str,
                    login: &'a str,
                }
                let choices: Vec<Choice> = host
                    .as_deref()
                    .map(|host| {
                        vault
                            .as_ref()
                            .map(|unlocked| {
                                unlocked
                                    .entries()
                                    .iter()
                                    .filter(|entry| site_matches(&entry.site, host))
                                    .map(|entry| Choice {
                                        id: entry.id,
                                        site: &entry.site,
                                        login: &entry.login,
                                    })
                                    .collect()
                            })
                            .unwrap_or_default()
                    })
                    .unwrap_or_default();
                let reason = if vault.is_none() { "locked" } else { "none" };
                if let Ok(json) = serde_json::to_string(&choices) {
                    let _ = tab.webview.evaluate_script(&format!(
                        "window.ariAutofillChoices && window.ariAutofillChoices({json}, '{reason}')"
                    ));
                }
            }
            Event::UserEvent(UserEvent::AutofillPick(tab_id, id, password)) => {
                let Some(tab) = tabs.iter().find(|tab| tab.id == tab_id) else {
                    return;
                };
                let host = url::Url::parse(&tab.url)
                    .ok()
                    .and_then(|parsed| parsed.host_str().map(str::to_lowercase));
                let value = host.and_then(|host| {
                    vault
                        .as_ref()
                        .and_then(|unlocked| unlocked.entry(id))
                        .filter(|entry| site_matches(&entry.site, &host))
                        .map(|entry| {
                            if password {
                                entry.password.clone()
                            } else {
                                entry.login.clone()
                            }
                        })
                });
                if let Some(value) = value {
                    if let Ok(json) = serde_json::to_string(&value) {
                        let _ = tab.webview.evaluate_script(&format!(
                            "window.ariAutofillValue && window.ariAutofillValue({json})"
                        ));
                    }
                }
            }
            Event::UserEvent(UserEvent::VaultReveal(id)) => {
                if let Some(entry) = vault.as_ref().and_then(|unlocked| unlocked.entry(id)) {
                    if let Ok(password) = serde_json::to_string(&entry.password) {
                        let _ = menu.evaluate_script(&format!(
                            "window.ari && window.ari.vaultSecret({id}, {password})"
                        ));
                    }
                }
            }
            Event::UserEvent(UserEvent::ToggleMenu) => {
                menu_open = !menu_open;
                if menu_open {
                    if sounds && theme != Theme::Eco {
                        play_sound(MENU_OPEN_SOUND, false);
                    }
                    refresh_theme(&sidebar, &menu, theme, &tabs, active);
                    sync_menu(&menu, &bookmarks, &history, &downloads, search_engine, theme, sounds, &download_label(&download_dir));
                    sync_vault(&menu, vault.as_ref(), None);
                    let _ = menu.set_bounds(menu_bounds(&window));
                }
                set_menu(menu_open, &menu, &sidebar, tabs.get(active));
                if menu_open {
                    raise_webview(&menu);
                    let _ = menu.focus();
                }
            }
            Event::UserEvent(UserEvent::CloseMenu) => close_menu!(),
            Event::UserEvent(UserEvent::FocusAddress) => {
                close_menu!();
                focus_address(&sidebar);
            }
            Event::UserEvent(UserEvent::Navigate(input)) => {
                close_menu!();
                let url = to_url(&input, search_engine);
                if let Some(tab) = tabs.get_mut(active) {
                    tab.url = url.clone();
                    tab.title = title_for(&url);
                    let _ = tab.webview.load_url(&url);
                    let _ = tab.webview.focus();
                }
                sync_sidebar(&sidebar, &tabs, active, &bookmarks);
                refresh_theme(&sidebar, &menu, theme, &tabs, active);
            }
            Event::UserEvent(UserEvent::NewTab) if fs_tab.is_none() => {
                close_menu!();
                if let Some((id, webview)) = take_start_tab!() {
                    tabs.push(Tab::new(id, webview, START_URL.into()));
                    let target = tabs.len() - 1;
                    // тема могла смениться, пока заготовка ждала
                    apply_start_theme(&tabs[target], theme);
                    activate(&window, &tabs, &mut active, target, theme);
                    sync_sidebar(&sidebar, &tabs, active, &bookmarks);
                    refresh_theme(&sidebar, &menu, theme, &tabs, active);
                    focus_address(&sidebar);
                    if sounds && theme == Theme::Adaptive {
                        play_sound(NEW_TAB_SOUND_ADAPTIVE, false);
                    }
                    make_spare!();
                }
            }
            Event::UserEvent(UserEvent::ResumeSession) if fs_tab.is_none() => {
                close_menu!();
                let urls: Vec<String> = session
                    .drain(..)
                    .filter(|url| !is_start(url))
                    .take(50)
                    .collect();
                if urls.is_empty() {
                    focus_address(&sidebar);
                } else {
                    for url in urls {
                        let id = next_id;
                        next_id += 1;
                        if let Ok(webview) = create_tab(
                            &window,
                            proxy.clone(),
                            &root,
                            id,
                            &url,
                            content_bounds(&window),
                            false,
                            theme_background(theme),
                        ) {
                            tabs.push(Tab::new(id, webview, url.clone()));
                        }
                    }
                    let target = tabs.len() - 1;
                    activate(&window, &tabs, &mut active, target, theme);
                    sync_sidebar(&sidebar, &tabs, active, &bookmarks);
                    refresh_theme(&sidebar, &menu, theme, &tabs, active);
                    save_state(&bookmarks, &history, search_engine, theme, &session, sounds, download_dir.as_deref());
                }
            }
            Event::UserEvent(UserEvent::SwitchTab(index)) if fs_tab.is_none() => {
                close_menu!();
                if index < tabs.len() {
                    activate(&window, &tabs, &mut active, index, theme);
                    sync_sidebar(&sidebar, &tabs, active, &bookmarks);
                    refresh_theme(&sidebar, &menu, theme, &tabs, active);
                }
            }
            Event::UserEvent(UserEvent::CloseTab(index)) if fs_tab.is_none() => {
                close_menu!();
                if index < tabs.len() {
                    let closed = tabs[index].url.clone();
                    if !is_start(&closed) {
                        closed_tabs.push(closed);
                        if closed_tabs.len() > 20 {
                            closed_tabs.remove(0);
                        }
                    }
                    drop(tabs.remove(index));
                    if tabs.is_empty() {
                        match take_start_tab!() {
                            Some((id, webview)) => {
                                tabs.push(Tab::new(id, webview, START_URL.into()));
                                active = 0;
                                apply_start_theme(&tabs[0], theme);
                                make_spare!();
                            }
                            None => *control_flow = ControlFlow::Exit,
                        }
                    } else {
                        if index < active {
                            active -= 1;
                        } else if active >= tabs.len() {
                            active = tabs.len() - 1;
                        }
                    }
                    if !tabs.is_empty() {
                        let target = active;
                        activate(&window, &tabs, &mut active, target, theme);
                        sync_sidebar(&sidebar, &tabs, active, &bookmarks);
                        refresh_theme(&sidebar, &menu, theme, &tabs, active);
                    }
                }
            }
            Event::UserEvent(UserEvent::Fullscreen(id, on)) => {
                if on {
                    if fs_tab.is_none() && tabs.get(active).map(|tab| tab.id) == Some(id) {
                        fs_tab = Some(id);
                        close_menu!();
                        let size = window.inner_size();
                        let x = sidebar_width(&window);
                        fs_start =
                            (x, 0.0, (size.width as f64 - x).max(1.0), size.height as f64);
                        if window.fullscreen().is_some() {
                            // окно уже во весь экран: анимируем сразу
                            start_fs_anim!(true);
                            *control_flow = ControlFlow::WaitUntil(
                                Instant::now() + Duration::from_millis(16),
                            );
                        } else {
                            fs_window_changed = true;
                            fs_pending = Some(true);
                            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
                        }
                    }
                } else if fs_tab == Some(id) {
                    fs_tab = None;
                    if fs_window_changed {
                        // сначала возвращаем окно, анимация границ стартует по Resized
                        fs_pending = Some(false);
                        fs_window_changed = false;
                        window.set_fullscreen(None);
                    } else {
                        start_fs_anim!(false);
                        *control_flow =
                            ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(16));
                    }
                }
            }
            Event::UserEvent(UserEvent::Back) => {
                close_menu!();
                if let Some(tab) = tabs.get(active) {
                    let _ = tab.webview.go_back();
                }
            }
            Event::UserEvent(UserEvent::Forward) => {
                close_menu!();
                if let Some(tab) = tabs.get(active) {
                    let _ = tab.webview.go_forward();
                }
            }
            Event::UserEvent(UserEvent::Reload) => {
                close_menu!();
                if let Some(tab) = tabs.get(active) {
                    let _ = tab.webview.reload();
                }
            }
            Event::UserEvent(UserEvent::AddBookmark) => {
                if let Some(tab) = tabs.get(active) {
                    if !is_start(&tab.url) && !bookmarks.iter().any(|item| item.url == tab.url) {
                        bookmarks.push(Bookmark {
                            title: tab.title.clone(),
                            url: tab.url.clone(),
                        });
                        save_state(&bookmarks, &history, search_engine, theme, &session, sounds, download_dir.as_deref());
                        sync_sidebar(&sidebar, &tabs, active, &bookmarks);
                        sync_menu(&menu, &bookmarks, &history, &downloads, search_engine, theme, sounds, &download_label(&download_dir));
                    }
                }
            }
            Event::UserEvent(UserEvent::RemoveBookmark(index)) => {
                if index < bookmarks.len() {
                    bookmarks.remove(index);
                    save_state(&bookmarks, &history, search_engine, theme, &session, sounds, download_dir.as_deref());
                    sync_sidebar(&sidebar, &tabs, active, &bookmarks);
                    sync_menu(&menu, &bookmarks, &history, &downloads, search_engine, theme, sounds, &download_label(&download_dir));
                }
            }
            Event::UserEvent(UserEvent::OpenBookmark(index)) => {
                if let Some(bookmark) = bookmarks.get(index) {
                    let url = bookmark.url.clone();
                    close_menu!();
                    if let Some(tab) = tabs.get_mut(active) {
                        tab.url = url.clone();
                        tab.title = title_for(&url);
                        let _ = tab.webview.load_url(&url);
                        let _ = tab.webview.focus();
                    }
                    sync_sidebar(&sidebar, &tabs, active, &bookmarks);
                    refresh_theme(&sidebar, &menu, theme, &tabs, active);
                }
            }
            Event::UserEvent(UserEvent::OpenHistory(index)) => {
                if let Some(entry) = history.get(index) {
                    let url = entry.url.clone();
                    close_menu!();
                    if let Some(tab) = tabs.get_mut(active) {
                        tab.url = url.clone();
                        tab.title = title_for(&url);
                        let _ = tab.webview.load_url(&url);
                        let _ = tab.webview.focus();
                    }
                    sync_sidebar(&sidebar, &tabs, active, &bookmarks);
                    refresh_theme(&sidebar, &menu, theme, &tabs, active);
                }
            }
            Event::UserEvent(UserEvent::ClearHistory) => {
                history.clear();
                save_state(&bookmarks, &history, search_engine, theme, &session, sounds, download_dir.as_deref());
                sync_menu(&menu, &bookmarks, &history, &downloads, search_engine, theme, sounds, &download_label(&download_dir));
            }
            Event::UserEvent(UserEvent::ClearDownloads) => {
                downloads.clear();
                sync_menu(&menu, &bookmarks, &history, &downloads, search_engine, theme, sounds, &download_label(&download_dir));
            }
            Event::UserEvent(UserEvent::SetSearchEngine(engine)) => {
                search_engine = engine;
                save_state(&bookmarks, &history, search_engine, theme, &session, sounds, download_dir.as_deref());
                sync_menu(&menu, &bookmarks, &history, &downloads, search_engine, theme, sounds, &download_label(&download_dir));
            }
            Event::UserEvent(UserEvent::SetupDone) => {
                setup_done = true;
                save_state(&bookmarks, &history, search_engine, theme, &session, sounds, download_dir.as_deref());
                // отметка, что мастер пройден: при следующем запуске не показываем
                let _ = std::fs::write(setup_file(), b"1");
                for tab in &tabs {
                    if is_start(&tab.url) {
                        let _ = tab
                            .webview
                            .evaluate_script("window.ariFinishSetup && window.ariFinishSetup()");
                    }
                }
                focus_address(&sidebar);
            }
            Event::UserEvent(UserEvent::SetTheme(next)) => {
                if theme != next {
                    theme = next;
                    save_state(&bookmarks, &history, search_engine, theme, &session, sounds, download_dir.as_deref());
                    sync_menu(&menu, &bookmarks, &history, &downloads, search_engine, theme, sounds, &download_label(&download_dir));
                    refresh_theme(&sidebar, &menu, theme, &tabs, active);
                    sync_app_icon(&window, theme, &mut window_icon);
                }
            }
            Event::UserEvent(UserEvent::PickDownloadDir) => {
                #[cfg(windows)]
                if let Some(dir) = pick_folder(window.hwnd(), "Куда скачивать файлы") {
                    download_dir = Some(dir.display().to_string());
                    save_state(&bookmarks, &history, search_engine, theme, &session, sounds, download_dir.as_deref());
                    for tab in &tabs {
                        set_download_dir(&tab.webview, &dir);
                    }
                    sync_menu(&menu, &bookmarks, &history, &downloads, search_engine, theme, sounds, &download_label(&download_dir));
                }
            }
            Event::UserEvent(UserEvent::SetSounds(on)) => {
                sounds = on;
                save_state(&bookmarks, &history, search_engine, theme, &session, sounds, download_dir.as_deref());
                sync_menu(&menu, &bookmarks, &history, &downloads, search_engine, theme, sounds, &download_label(&download_dir));
            }
            Event::UserEvent(UserEvent::SetDefaultBrowser) => {
                #[cfg(windows)]
                register_default_browser();
            }
            Event::UserEvent(UserEvent::SiteColor(id, color)) => {
                let valid = color.is_empty() || (color.len() <= 64 && parse_rgb(&color).is_some());
                if valid {
                    if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) {
                        let color = if color.is_empty() || is_start(&tab.url) {
                            None
                        } else {
                            Some(color)
                        };
                        if tab.site_color != color {
                            tab.site_color = color;
                            let _ = tab.webview.set_background_color(tab_background(tab, theme));
                            if id == tabs.get(active).map(|tab| tab.id).unwrap_or(usize::MAX)
                                && theme == Theme::Adaptive
                            {
                                refresh_theme(&sidebar, &menu, theme, &tabs, active);
                            }
                        }
                    }
                }
            }
            Event::UserEvent(UserEvent::DownloadStarted(url, path, ask)) => {
                // комета летит от курсора к «трём полоскам», там вспыхивает точка
                if let Some(tab) = tabs.get(active) {
                    #[cfg(windows)]
                    let spot = cursor_in_webview(&tab.webview);
                    #[cfg(not(windows))]
                    let spot: Option<(i32, i32)> = None;
                    match spot {
                        Some((x, y)) => {
                            last_comet = Some((Instant::now(), x, y));
                            let _ = tab.webview.evaluate_script(&format!(
                                "window.__ariComet && window.__ariComet({x}, {y})"
                            ));
                        }
                        None => {
                            let _ = tab
                                .webview
                                .evaluate_script("window.__ariComet && window.__ariComet()");
                        }
                    }
                }
                let _ = sidebar.evaluate_script("window.ari && window.ari.pulseMenu()");
                // Shift+клик: спрашиваем, куда сохранить, файл перенесём по завершении
                if ask {
                    #[cfg(windows)]
                    if let Some(target) = pick_save(window.hwnd(), Path::new(&path)) {
                        pending_saves.push((url.clone(), target));
                    }
                }
                let name = Path::new(&path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_string)
                    .filter(|name| !name.is_empty())
                    .or_else(|| {
                        url.split(['?', '#'])
                            .next()
                            .and_then(|url| url.rsplit('/').next())
                            .filter(|name| !name.is_empty())
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| "загрузка".into());
                downloads.push(DownloadEntry {
                    url,
                    name,
                    path,
                    done: false,
                    ok: true,
                });
                sync_menu(&menu, &bookmarks, &history, &downloads, search_engine, theme, sounds, &download_label(&download_dir));
            }
            Event::UserEvent(UserEvent::DownloadCompleted(url, path, ok)) => {
                let finished = path.clone();
                if let Some(entry) = downloads
                    .iter_mut()
                    .rev()
                    .find(|entry| entry.url == url && !entry.done)
                {
                    entry.done = true;
                    entry.ok = ok;
                    if let Some(path) = path {
                        entry.path = path;
                    }
                }
                // Shift+клик: переносим скачанное туда, куда выбрал пользователь
                if let Some(index) = pending_saves.iter().position(|(pending, _)| pending == &url) {
                    let (_, target) = pending_saves.remove(index);
                    if ok {
                        if let Some(source) = finished {
                            if source != target.display().to_string() {
                                // на Windows rename не перезаписывает существующий
                                // файл: при отказе убираем выбранный файл и пробуем
                                // ещё раз, затем копируем через границы дисков
                                if std::fs::rename(&source, &target).is_err() {
                                    let _ = std::fs::remove_file(&target);
                                    if std::fs::rename(&source, &target).is_err() {
                                        let _ = std::fs::copy(&source, &target)
                                            .and_then(|_| std::fs::remove_file(&source));
                                    }
                                }
                            }
                        }
                    }
                }
                sync_menu(&menu, &bookmarks, &history, &downloads, search_engine, theme, sounds, &download_label(&download_dir));
            }
            Event::UserEvent(UserEvent::SidebarLoaded) => sidebar_loaded = true,
            Event::UserEvent(UserEvent::Loading(id, loading)) => {
                if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) {
                    tab.loading = loading;
                }
                // бар принадлежит активной вкладке: чужая загрузка её не трогает
                if tabs.get(active).map(|tab| tab.id) == Some(id) {
                    let _ = sidebar.evaluate_script(&format!(
                        "window.ari && window.ari.setLoading({loading})"
                    ));
                }
            }
            Event::UserEvent(UserEvent::Loaded(id, url)) => {
                // заготовка вкладки тоже грузится, но окно ждёт именно видимую
                if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) {
                    tab.loading = false;
                }
                if tabs.iter().any(|tab| tab.id == id) {
                    first_tab_loaded = true;
                }
                let title = title_for(&url);
                let start = is_start(&url);
                if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) {
                    tab.url = url;
                    tab.title = title;
                    // полотно под страницей: цвет темы для своих, цвет сайта
                    // или белый для чужих (иначе прозрачные страницы темнеют)
                    let _ = tab.webview.set_background_color(tab_background(tab, theme));
                    let title_proxy = proxy.clone();
                    let _ = tab.webview.evaluate_script_with_callback(
                        "document.title",
                        move |value| {
                            let _ = title_proxy.send_event(UserEvent::Title(id, value));
                        },
                    );
                }
                if start {
                    if let Some(tab) = tabs.iter().find(|tab| tab.id == id) {
                        apply_start_theme(tab, theme);
                        apply_update_ui(&tab.webview, &pending_update, updating, update_error);
                        if !setup_done {
                            // мастер поверх стартовой; сам решит, что показать
                            let _ = tab
                                .webview
                                .evaluate_script("window.ariShowSetup && window.ariShowSetup()");
                        }
                    }
                }
                if id == tabs.get(active).map(|tab| tab.id).unwrap_or(usize::MAX) {
                    // комета скачивания: если её закрыло новой вкладкой,
                    // дорисовываем поверх уже загруженной страницы
                    if let Some((x, y)) = replay_comet.take() {
                        if let Some(tab) = tabs.get(active) {
                            let _ = tab.webview.evaluate_script(&format!(
                                "window.__ariComet && window.__ariComet({x}, {y})"
                            ));
                        }
                    }
                    refresh_theme(&sidebar, &menu, theme, &tabs, active);
                }
                sync_sidebar(&sidebar, &tabs, active, &bookmarks);
            }
            Event::UserEvent(UserEvent::UpdateAvailable(found)) => {
                if pending_update.is_none() && !updating {
                    pending_update = Some(found);
                    updating = false;
                    update_error = false;
                    sync_update_ui(
                        &tabs,
                        spare.as_ref().map(|(_, webview)| webview),
                        &pending_update,
                        updating,
                        update_error,
                    );
                }
            }
            Event::UserEvent(UserEvent::UpdateStart) => {
                if !updating {
                    if let Some(info) = pending_update.clone() {
                        updating = true;
                        update_error = false;
                        sync_update_ui(
                            &tabs,
                            spare.as_ref().map(|(_, webview)| webview),
                            &pending_update,
                            updating,
                            update_error,
                        );
                        let download_proxy = proxy.clone();
                        std::thread::spawn(move || {
                            let safe: String = info
                                .version
                                .chars()
                                .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
                                .collect();
                            let path = std::env::temp_dir()
                                .join("ari-update")
                                .join(format!("ari-setup-{safe}.exe"));
                            let result = update::download(&info.url, &path).map(|_| path);
                            let _ = download_proxy.send_event(UserEvent::UpdateReady(result));
                        });
                    }
                }
            }
            Event::UserEvent(UserEvent::UpdateReady(result)) => match result {
                Ok(path) => {
                    let install_dir = std::env::current_exe()
                        .ok()
                        .and_then(|exe| exe.parent().map(Path::to_path_buf));
                    let mut launched = false;
                    if let Some(dir) = install_dir {
                        let urls = session_urls(&tabs);
                        if !urls.is_empty() {
                            session = urls;
                        }
                        save_state(&bookmarks, &history, search_engine, theme, &session, sounds, download_dir.as_deref());
                        #[cfg(windows)]
                        {
                            use std::os::windows::process::CommandExt;
                            let ok = std::process::Command::new(&path)
                                .args(["--silent", &dir.display().to_string()])
                                .creation_flags(0x0800_0000)
                                .spawn()
                                .is_ok();
                            launched = ok;
                        }
                    }
                    if launched {
                        let _ = window.set_visible(false);
                        *control_flow = ControlFlow::Exit;
                    } else {
                        updating = false;
                        update_error = true;
                        sync_update_ui(
                            &tabs,
                            spare.as_ref().map(|(_, webview)| webview),
                            &pending_update,
                            updating,
                            update_error,
                        );
                    }
                }
                Err(_) => {
                    updating = false;
                    update_error = true;
                    sync_update_ui(
                        &tabs,
                        spare.as_ref().map(|(_, webview)| webview),
                        &pending_update,
                        updating,
                        update_error,
                    );
                }
            },
            Event::UserEvent(UserEvent::Title(id, raw)) => {
                // wry отдаёт результат eval как JSON, поэтому строку нужно распаковать
                let title = serde_json::from_str::<String>(&raw).unwrap_or(raw);
                let title: String = title.trim().chars().take(80).collect();
                if !title.is_empty() {
                    let mut recorded = None;
                    if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) {
                        tab.title = title.clone();
                        if !is_start(&tab.url) {
                            recorded = Some((tab.url.clone(), title.clone()));
                        }
                    }
                    if let Some((url, title)) = recorded {
                        remember(&mut history, &title, &url);
                        save_state(&bookmarks, &history, search_engine, theme, &session, sounds, download_dir.as_deref());
                        sync_menu(&menu, &bookmarks, &history, &downloads, search_engine, theme, sounds, &download_label(&download_dir));
                    }
                    sync_sidebar(&sidebar, &tabs, active, &bookmarks);
                }
            }
            Event::UserEvent(UserEvent::NewWindow(url)) if fs_tab.is_none() => {
                close_menu!();
                let id = next_id;
                next_id += 1;
                let bounds = content_bounds(&window);
                if let Ok(webview) = create_tab(
                    &window,
                    proxy.clone(),
                    &root,
                    id,
                    &url,
                    bounds,
                    false,
                    WEB_BG,
                ) {
                    tabs.push(Tab::new(id, webview, url.clone()));
                    let target = tabs.len() - 1;
                    activate(&window, &tabs, &mut active, target, theme);
                    sync_sidebar(&sidebar, &tabs, active, &bookmarks);
                    refresh_theme(&sidebar, &menu, theme, &tabs, active);
                    // новая вкладка (например, рекламное окно после скачивания)
                    // не должна прятать комету: повторим её поверх
                    if let Some((at, x, y)) = last_comet {
                        if at.elapsed() < Duration::from_millis(3000) {
                            replay_comet = Some((x, y));
                            last_comet = None;
                        }
                    }
                }
            }
            Event::UserEvent(UserEvent::Shortcut(name)) => match name.as_str() {
                "new-tab" => {
                    let _ = proxy.send_event(UserEvent::NewTab);
                }
                "reopen-tab" => {
                    if let Some(url) = closed_tabs.pop() {
                        let _ = proxy.send_event(UserEvent::NewWindow(url));
                    }
                }
                "close-tab" => {
                    let _ = proxy.send_event(UserEvent::CloseTab(active));
                }
                "next-tab" if !tabs.is_empty() => {
                    let _ = proxy.send_event(UserEvent::SwitchTab((active + 1) % tabs.len()));
                }
                "prev-tab" if !tabs.is_empty() => {
                    let _ = proxy
                        .send_event(UserEvent::SwitchTab((active + tabs.len() - 1) % tabs.len()));
                }
                "focus-address" => focus_address(&sidebar),
                "reload" => {
                    let _ = proxy.send_event(UserEvent::Reload);
                }
                "back" => {
                    let _ = proxy.send_event(UserEvent::Back);
                }
                "forward" => {
                    let _ = proxy.send_event(UserEvent::Forward);
                }
                "bookmark" => {
                    let _ = proxy.send_event(UserEvent::AddBookmark);
                }
                "find" => {
                    if let Some(tab) = tabs.get(active) {
                        let _ = tab
                            .webview
                            .evaluate_script("window.__ariFind && window.__ariFind.open()");
                    }
                }
                "zoom-in" | "zoom-out" | "zoom-reset" => {
                    if let Some(tab) = tabs.get_mut(active) {
                        tab.zoom = match name.as_str() {
                            "zoom-in" => (tab.zoom + 0.1).min(3.0),
                            "zoom-out" => (tab.zoom - 0.1).max(0.3),
                            _ => 1.0,
                        };
                        let controller = tab.webview.controller();
                        unsafe {
                            let _ = controller.SetZoomFactor(tab.zoom);
                        }
                    }
                    sync_sidebar(&sidebar, &tabs, active, &bookmarks);
                }
                "print" => {
                    if let Some(tab) = tabs.get(active) {
                        let _ = tab.webview.print();
                    }
                }
                _ => {}
            },
            Event::UserEvent(UserEvent::AudioState(id, playing)) => {
                if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) {
                    tab.playing = playing;
                }
                sync_sidebar(&sidebar, &tabs, active, &bookmarks);
            }
            Event::UserEvent(UserEvent::MuteTab(index)) => {
                if let Some(tab) = tabs.get_mut(index) {
                    tab.muted = !tab.muted;
                    #[cfg(windows)]
                    if let Ok(core8) = tab
                        .webview
                        .webview()
                        .cast::<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8>()
                    {
                        unsafe {
                            let _ = core8.SetIsMuted(tab.muted);
                        }
                    }
                }
                sync_sidebar(&sidebar, &tabs, active, &bookmarks);
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::site_matches;

    #[test]
    fn site_match_rules() {
        assert!(site_matches("example.com", "example.com"));
        assert!(site_matches("example.com", "login.example.com"));
        assert!(site_matches("Example.COM", "example.com"));
        assert!(!site_matches("example.com", "evil-example.com"));
        assert!(!site_matches("example.com", "example.com.evil.com"));
        assert!(!site_matches("", "example.com"));
        // запись сохранена ссылкой, с www или портом
        assert!(site_matches("https://example.com/login", "example.com"));
        assert!(site_matches("www.example.com", "example.com"));
        assert!(site_matches("example.com:443", "example.com"));
    }

    #[test]
    fn start_page_is_only_ours() {
        use super::is_start;
        assert!(is_start("ari://localhost/start.html"));
        assert!(is_start("http://ari.localhost/start.html"));
        assert!(is_start("http://ari.localhost/start.html?fresh=1"));
        // чужой сайт с таким же путём не должен считаться стартовой
        assert!(!is_start("https://example.com/start.html"));
        assert!(!is_start("http://localhost/start.html"));
        assert!(!is_start("not a url"));
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_roundtrip() {
        use super::{protect_key, unprotect_key};

        let key = [7u8; 32];
        let protected = protect_key(&key).expect("защита ключа");
        assert_ne!(protected, key);
        let back = unprotect_key(&protected).expect("раскрытие ключа");
        assert_eq!(back, key);
    }

    #[test]
    fn ui_protocol_stays_inside_root() {
        use super::ui_response;

        let dir = std::env::temp_dir().join("ari-ui-protocol-test");
        let root = dir.join("ui");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("index.html"), b"ok").unwrap();
        std::fs::write(dir.join("secret.txt"), b"secret").unwrap();

        assert_eq!(ui_response(&root, "/index.html").status().as_u16(), 200);
        assert_eq!(ui_response(&root, "/../secret.txt").status().as_u16(), 403);
        // абсолютный путь в обход корня (на Windows это C:\... или \...)
        let outside = dir.join("secret.txt");
        for path in [
            outside.display().to_string(),
            format!("/{}", outside.display().to_string().replace('\\', "/")),
        ] {
            assert_eq!(ui_response(&root, &path).status().as_u16(), 403, "{path}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
