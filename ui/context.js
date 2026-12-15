(() => {
  if (window.__ariContextMenu) return;
  window.__ariContextMenu = true;

  const send = message => window.ipc && window.ipc.postMessage(message);
  let host = null;

  const close = () => {
    if (host) {
      host.remove();
      host = null;
    }
  };

  const fallbackCopy = text => {
    const area = document.createElement('textarea');
    area.value = text;
    area.style.cssText = 'position:fixed;top:0;left:0;opacity:0;pointer-events:none';
    document.body.appendChild(area);
    area.select();
    try { document.execCommand('copy'); } catch {}
    area.remove();
  };

  const copy = text => {
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).catch(() => fallbackCopy(text));
    } else {
      fallbackCopy(text);
    }
  };

  const copyImage = image => {
    const url = image.currentSrc || image.src;
    if (!navigator.clipboard || !navigator.clipboard.write || !window.ClipboardItem) {
      copy(url);
      return;
    }
    try {
      const canvas = document.createElement('canvas');
      canvas.width = image.naturalWidth || image.width;
      canvas.height = image.naturalHeight || image.height;
      canvas.getContext('2d').drawImage(image, 0, 0);
      canvas.toBlob(blob => {
        if (!blob) { copy(url); return; }
        navigator.clipboard.write([new ClipboardItem({ [blob.type]: blob })]).catch(() => copy(url));
      }, 'image/png');
    } catch {
      copy(url);
    }
  };

  const style = `
    .menu {
      /* цвета темы: в оболочке есть --adapt-*/--ink, в странице их кладёт Rust */
      --ctx-ink: var(--ari-ink, var(--ink, #4a3348));
      --ctx-strong: var(--ari-ink-strong, var(--ink-strong, #3f2a43));
      --ctx-dim: var(--ari-ink-dim, var(--ink-dim, #7d607a));
      --ctx-accent: var(--ari-accent, var(--adapt-accent, #d1669a));
      --ctx-soft: var(--ari-accent-soft, var(--adapt-accent-soft, rgba(209, 102, 154, .14)));
      --ctx-brand: var(--ari-brand-c, var(--adapt-brand-c, #bedfe9));
      --ctx-panel: var(--ari-surface-solid, var(--adapt-surface-solid, #fff1f8));
      --ctx-line: var(--ari-border, var(--adapt-border, rgba(90, 50, 90, .12)));
      position: fixed;
      min-width: 252px;
      /* много пунктов на низком окне: меню прокручивается, а не уезжает за край */
      max-height: calc(100vh - 16px);
      overflow-y: auto;
      padding: 7px;
      border: 1px solid transparent;
      border-radius: 18px;
      /* стекло панели + градиентная обводка из цвета темы */
      background:
        linear-gradient(
          color-mix(in srgb, var(--ctx-panel) 86%, transparent),
          color-mix(in srgb, var(--ctx-panel) 86%, transparent)
        ) padding-box,
        linear-gradient(
          135deg,
          color-mix(in srgb, var(--ctx-accent) 65%, transparent),
          transparent 45%,
          color-mix(in srgb, var(--ctx-brand) 55%, transparent)
        ) border-box;
      -webkit-backdrop-filter: blur(22px) saturate(1.3);
              backdrop-filter: blur(22px) saturate(1.3);
      box-shadow:
        0 26px 64px rgba(20, 6, 24, .42),
        0 2px 8px rgba(20, 6, 24, .22),
        inset 0 1px 0 rgba(255, 255, 255, .22);
      color: var(--ctx-ink);
      font: 13px/1.35 "Segoe UI Variable Display", "Segoe UI", sans-serif;
      pointer-events: auto;
      user-select: none;
      animation: pop .2s cubic-bezier(.2, .8, .2, 1);
      transform-origin: top left;
    }
    @keyframes pop {
      from { opacity: 0; transform: scale(.95) translateY(-5px); }
    }
    button {
      display: flex;
      width: 100%;
      align-items: center;
      gap: 10px;
      margin: 1px 0;
      padding: 8px 10px;
      border: 0;
      border-radius: 11px;
      background: transparent;
      color: inherit;
      font: inherit;
      text-align: left;
      white-space: nowrap;
      cursor: pointer;
      transition: background .18s ease, color .18s ease, transform .18s ease;
      animation: item-in .26s cubic-bezier(.2, .8, .2, 1) both;
    }
    @keyframes item-in {
      from { opacity: 0; transform: translateY(-3px); }
    }
    button:nth-of-type(1) { animation-delay: .02s; }
    button:nth-of-type(2) { animation-delay: .045s; }
    button:nth-of-type(3) { animation-delay: .07s; }
    button:nth-of-type(4) { animation-delay: .095s; }
    button:nth-of-type(5) { animation-delay: .12s; }
    button:nth-of-type(6) { animation-delay: .145s; }
    button:nth-of-type(7) { animation-delay: .17s; }
    button:nth-of-type(8) { animation-delay: .195s; }
    button:nth-of-type(9) { animation-delay: .22s; }
    button:nth-of-type(n+10) { animation-delay: .245s; }
    button:hover {
      background: linear-gradient(90deg, var(--ctx-soft), transparent 85%);
      color: var(--ctx-strong);
      transform: translateX(2px);
    }
    button:focus-visible {
      outline: 2px solid color-mix(in srgb, var(--ctx-accent) 60%, transparent);
      outline-offset: -2px;
    }
    .ic {
      display: grid;
      width: 24px;
      height: 24px;
      flex: 0 0 24px;
      place-items: center;
      border-radius: 8px;
      background: linear-gradient(135deg, var(--ctx-soft), transparent);
      box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--ctx-accent) 22%, transparent);
      color: var(--ctx-accent);
      font-size: 12px;
    }
    kbd {
      margin-left: auto;
      padding: 2px 7px;
      border-radius: 7px;
      background: rgba(127, 90, 120, .1);
      color: var(--ctx-dim);
      font: 10px "Segoe UI", sans-serif;
      letter-spacing: .3px;
    }
    .menu::-webkit-scrollbar { width: 7px; }
    .menu::-webkit-scrollbar-thumb { background: color-mix(in srgb, var(--ctx-ink) 22%, transparent); border-radius: 8px; }
    .menu::-webkit-scrollbar-track { background: transparent; }
    hr {
      height: 1px;
      margin: 6px 10px;
      border: 0;
      background: linear-gradient(90deg, transparent, var(--ctx-line), transparent);
    }
  `;

  const show = (items, x, y) => {
    close();
    host = document.createElement('ari-context-menu');
    host.style.cssText = 'position:fixed;inset:0;z-index:2147483647;pointer-events:none';

    const root = host.attachShadow({ mode: 'open' });
    const sheet = document.createElement('style');
    sheet.textContent = style;
    root.append(sheet);

    const menu = document.createElement('div');
    menu.className = 'menu';
    menu.setAttribute('role', 'menu');

    items.forEach(item => {
      if (item === '-') {
        menu.append(document.createElement('hr'));
        return;
      }
      const button = document.createElement('button');
      button.type = 'button';
      button.setAttribute('role', 'menuitem');

      const icon = document.createElement('span');
      icon.className = 'ic';
      icon.textContent = item.icon;
      const label = document.createElement('span');
      label.textContent = item.label;
      button.append(icon, label);

      if (item.hint) {
        const hint = document.createElement('kbd');
        hint.textContent = item.hint;
        button.append(hint);
      }

      // не забирать фокус у поля: «Отменить», «Вырезать», «Вставить»
      // работают только с активным редактируемым элементом
      button.addEventListener('mousedown', event => event.preventDefault());
      button.addEventListener('click', () => {
        close();
        item.run();
      });
      menu.append(button);
    });

    root.append(menu);
    document.documentElement.append(host);

    const width = menu.offsetWidth;
    const height = menu.offsetHeight;
    menu.style.left = Math.max(8, Math.min(x, innerWidth - width - 8)) + 'px';
    menu.style.top = Math.max(8, Math.min(y, innerHeight - height - 8)) + 'px';
    // раскрывается от угла, ближайшего к курсору
    menu.style.transformOrigin =
      `${x > innerWidth / 2 ? 'right' : 'left'} ${y > innerHeight / 2 ? 'bottom' : 'top'}`;
  };

  window.addEventListener('contextmenu', event => {
    event.preventDefault();
    event.stopPropagation();

    const target = event.target;
    const closest = selector => (target && target.closest ? target.closest(selector) : null);
    const linkNode = closest('a[href]');
    const link = linkNode ? linkNode.href : '';
    const image = closest('img[src]');
    const editable = closest('input, textarea, [contenteditable]:not([contenteditable="false"])');
    const selection = String(window.getSelection ? getSelection() : '');

    const items = [];
    const push = (icon, label, run, hint) => items.push({ icon, label, run, hint });

    const paste = async () => {
      try {
        const text = await navigator.clipboard.readText();
        document.execCommand('insertText', false, text);
      } catch {
        document.execCommand('paste');
      }
    };
    const selectAll = () => {
      if (editable && editable.select) editable.select();
      else document.execCommand('selectAll');
    };

    if (editable) {
      push('↶', 'Отменить', () => document.execCommand('undo'), 'Ctrl+Z');
      push('↷', 'Повторить', () => document.execCommand('redo'), 'Ctrl+Y');
      items.push('-');
      push('✂', 'Вырезать', () => document.execCommand('cut'), 'Ctrl+X');
      push('⧉', 'Копировать', () => document.execCommand('copy'), 'Ctrl+C');
      push('⇩', 'Вставить', paste, 'Ctrl+V');
      push('▭', 'Выделить всё', selectAll, 'Ctrl+A');
      items.push('-');
    }

    if (link) {
      push('↗', 'Открыть ссылку', () => send('ctx-open ' + link));
      push('＋', 'Открыть в новой вкладке', () => send('ctx-new-tab ' + link));
      push('⧉', 'Копировать ссылку', () => copy(link));
      items.push('-');
    }

    if (image) {
      const src = image.currentSrc || image.src;
      push('↗', 'Открыть картинку', () => send('ctx-new-tab ' + src));
      push('⧉', 'Копировать картинку', () => copyImage(image));
      push('⧉', 'Копировать адрес картинки', () => copy(src));
      items.push('-');
    }

    if (!editable && selection.trim()) {
      push('⧉', 'Копировать', () => copy(selection), 'Ctrl+C');
      items.push('-');
    }

    push('←', 'Назад', () => send('ctx-back'), 'Alt+←');
    push('→', 'Вперёд', () => send('ctx-forward'), 'Alt+→');
    push('↻', 'Обновить', () => send('ctx-reload'), 'F5');
    push('⧉', 'Копировать адрес страницы', () => copy(location.href));
    push('▭', 'Выделить всё', () => document.execCommand('selectAll'));
    push('⎙', 'Печать', () => window.print(), 'Ctrl+P');

    show(items, event.clientX, event.clientY);
    return false;
  }, true);

  window.addEventListener('mousedown', event => {
    if (host && !event.composedPath().includes(host)) close();
  }, true);

  window.addEventListener('keydown', event => {
    if (event.key === 'Escape') close();
  }, true);
  window.addEventListener('blur', close);
  window.addEventListener('resize', close);
  window.addEventListener('scroll', close, true);
})();
