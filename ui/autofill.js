// Плашка ari у полей входа. По клику Rust проверяет домен вкладки и присылает
// список сохранённых аккаунтов; выбранный логин или пароль заполняет только
// текущее поле. Пароли страница получает лишь после выбора пользователя.
(() => {
  if (window.top !== window) return;

  const visible = el => {
    const r = el.getBoundingClientRect();
    const style = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && style.visibility !== 'hidden' && style.display !== 'none';
  };

  const setValue = (el, value) => {
    const proto = el instanceof HTMLTextAreaElement
      ? HTMLTextAreaElement.prototype
      : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, value);
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  };

  const LOGIN_HINT = /(email|e-mail|login|user|account|identifier|pass|phone|tel|почт|логин|адрес|парол)/i;

  const isLoginField = el => {
    if (el.tagName !== 'INPUT') return false;
    const type = (el.type || '').toLowerCase();
    if (type === 'password' || type === 'email') return true;
    if (!['text', 'tel', ''].includes(type)) return false;
    const auto = (el.autocomplete || '').toLowerCase();
    if (auto.includes('username') || auto.includes('email') || auto.includes('password')) return true;
    const hint = [el.name, el.id, el.placeholder, el.getAttribute('aria-label')].join(' ');
    return LOGIN_HINT.test(hint);
  };

  const pickTarget = () => {
    const focused = document.activeElement;
    if (focused && isLoginField(focused) && visible(focused)) return focused;
    const fields = [...document.querySelectorAll('input')].filter(el => isLoginField(el) && visible(el));
    return fields.find(el => el.type === 'password') || fields[0] || null;
  };

  const style = document.createElement('style');
  style.textContent = `
    #ari-autofill {
      position: fixed;
      z-index: 2147483647;
      width: 18px;
      height: 18px;
      border-radius: 50%;
      /* цвета темы Rust кладёт в страницу как --ari-chip-*; без них пастель */
      background:
        radial-gradient(circle at 33% 27%, rgba(255,255,255,.9) 0 8%, rgba(255,255,255,0) 32%),
        radial-gradient(circle at 30% 34%, var(--ari-chip-a, #ff8ab2), transparent 62%),
        radial-gradient(circle at 70% 44%, var(--ari-chip-c, #6cbceb), transparent 66%),
        radial-gradient(circle at 52% 78%, var(--ari-chip-accent, #ffa876), transparent 66%),
        var(--ari-chip-base, #f4c9e3);
      box-shadow: 0 2px 8px rgba(90, 50, 100, .28), inset 0 0 0 .5px rgba(255,255,255,.6);
      cursor: pointer;
      user-select: none;
      transition: transform .12s ease, opacity .2s ease;
    }
    #ari-autofill:hover { transform: scale(1.12); }
    #ari-autofill.miss { animation: ari-miss .45s ease; opacity: .55; }
    @keyframes ari-miss {
      0%, 100% { transform: translateX(0); }
      25% { transform: translateX(-2px); }
      75% { transform: translateX(2px); }
    }
    #ari-tip {
      position: fixed;
      z-index: 2147483647;
      max-width: 260px;
      padding: 6px 10px;
      border-radius: 10px;
      background: rgba(63, 42, 67, .94);
      color: #fff;
      font: 12px/1.35 "Segoe UI", sans-serif;
      box-shadow: 0 6px 18px rgba(40, 20, 40, .3);
      pointer-events: none;
    }
    #ari-choices {
      position: fixed;
      z-index: 2147483647;
      display: grid;
      gap: 2px;
      min-width: 180px;
      max-height: 240px;
      overflow: auto;
      padding: 5px;
      border-radius: 12px;
      background: #fffafd;
      box-shadow: 0 12px 30px rgba(70, 30, 60, .26);
      font: 12.5px/1.3 "Segoe UI", sans-serif;
    }
    #ari-choices button {
      padding: 7px 9px;
      border: 0;
      border-radius: 8px;
      background: transparent;
      color: #5a4058;
      font: inherit;
      text-align: left;
      cursor: pointer;
    }
    #ari-choices button:hover { background: #f7dcec; }
    #ari-choices small { display: block; color: #9b7f98; font-size: 10.5px; }
    #ari-save {
      position: fixed;
      top: 14px;
      right: 14px;
      z-index: 2147483647;
      display: grid;
      gap: 8px;
      width: 280px;
      padding: 12px 14px;
      border-radius: 14px;
      background: #fffafd;
      color: #5a4058;
      font: 12.5px/1.4 "Segoe UI", sans-serif;
      box-shadow: 0 14px 34px rgba(70, 30, 60, .28);
    }
    #ari-save .ari-save-row { display: flex; justify-content: flex-end; gap: 6px; }
    #ari-save button { padding: 5px 12px; border: 0; border-radius: 999px; font: inherit; cursor: pointer; }
    #ari-save .ok { background: linear-gradient(135deg, #f0b2cf, #dfa8e0); color: #4a2340; font-weight: 600; }
    #ari-save .no { background: transparent; color: #7d607a; }
    #ari-save .no:hover { background: rgba(90, 50, 90, .08); }
  `;
  let chip = null;
  let choices = null;
  let tip = null;
  let target = null;
  let actionField = null;
  let fillField = null;
  let resetTimer = null;

  const makeChip = () => {
    if (!document.documentElement) return null;
    document.documentElement.append(style);
    const el = document.createElement('div');
    el.id = 'ari-autofill';
    el.title = 'ari: заполнить поле';
    el.addEventListener('pointerdown', event => {
      event.preventDefault();
      event.stopPropagation();
    });
    el.addEventListener('click', event => {
      event.preventDefault();
      event.stopPropagation();
      actionField = target;
      if (window.ipc) window.ipc.postMessage('autofill');
    });
    document.documentElement.append(el);
    return el;
  };

  const showTip = text => {
    if (!chip) return;
    if (!tip) {
      tip = document.createElement('div');
      tip.id = 'ari-tip';
      document.documentElement.append(tip);
    }
    tip.textContent = text;
    tip.style.display = 'block';
    const r = chip.getBoundingClientRect();
    const box = tip.getBoundingClientRect();
    tip.style.left =
      Math.max(8, Math.min(Math.round(r.left - 190), innerWidth - box.width - 8)) + 'px';
    tip.style.top =
      Math.max(8, Math.min(Math.round(r.bottom + 6), innerHeight - box.height - 8)) + 'px';
    clearTimeout(resetTimer);
    resetTimer = setTimeout(() => {
      if (tip) tip.style.display = 'none';
      if (chip) chip.classList.remove('miss');
    }, 2600);
  };

  const closeChoices = () => {
    if (choices) {
      choices.remove();
      choices = null;
    }
  };

  const fieldKind = () => actionField && actionField.type === 'password' ? 'password' : 'login';

  const pick = id => {
    fillField = actionField;
    if (window.ipc) window.ipc.postMessage(`autofill-pick ${id} ${fieldKind()}`);
    closeChoices();
  };

  const openChoices = entries => {
    closeChoices();
    choices = document.createElement('div');
    choices.id = 'ari-choices';
    for (const entry of entries) {
      const button = document.createElement('button');
      button.type = 'button';
      const name = document.createElement('span');
      name.textContent = entry.login || entry.site;
      const site = document.createElement('small');
      site.textContent = entry.site;
      button.append(name, site);
      button.addEventListener('click', () => pick(entry.id));
      choices.append(button);
    }
    document.documentElement.append(choices);
    const r = chip.getBoundingClientRect();
    const box = choices.getBoundingClientRect();
    choices.style.left =
      Math.max(8, Math.min(Math.round(r.right - 190), innerWidth - box.width - 8)) + 'px';
    choices.style.top =
      Math.max(8, Math.min(Math.round(r.bottom + 6), innerHeight - box.height - 8)) + 'px';
  };

  // пересчёт не чаще кадра: MutationObserver на живой странице срабатывает
  // сотни раз в секунду, а каждый пересчёт читает геометрию всех полей
  let placeQueued = false;
  const queuePlace = () => {
    if (placeQueued) return;
    placeQueued = true;
    requestAnimationFrame(() => {
      placeQueued = false;
      place();
    });
  };

  const place = () => {
    target = pickTarget();
    if (!target) {
      if (chip) chip.style.display = 'none';
      // список выбора без поля, к которому он привязан, оставлять нельзя
      closeChoices();
      return;
    }
    if (!chip) chip = makeChip();
    if (!chip) return;
    const r = target.getBoundingClientRect();
    chip.style.display = 'block';
    chip.style.left =
      Math.max(8, Math.min(Math.round(r.right - 24), innerWidth - 26)) + 'px';
    chip.style.top =
      Math.max(8, Math.min(Math.round(r.top + r.height / 2 - 9), innerHeight - 26)) + 'px';
  };

  window.addEventListener('scroll', queuePlace, true);
  window.addEventListener('resize', place);
  window.addEventListener('focusin', place);
  document.addEventListener('pointerdown', event => {
    if (choices && !choices.contains(event.target) && event.target !== chip) closeChoices();
  }, true);
  const start = () => {
    if (!document.documentElement) return;
    new MutationObserver(queuePlace).observe(document.documentElement, {
      childList: true,
      subtree: true
    });
    place();
  };
  if (document.documentElement) start();
  else document.addEventListener('DOMContentLoaded', start, { once: true });

  // вызывается из Rust: список сохранённых аккаунтов для домена
  window.ariAutofillChoices = (entries, reason) => {
    if (!actionField) return;
    if (!entries || !entries.length) {
      if (!chip) return;
      chip.classList.add('miss');
      showTip(reason === 'locked'
        ? 'Сейф заперт: открой «Пароли» в меню'
        : 'Нет пароля для этого сайта');
      actionField = null;
      return;
    }
    if (entries.length === 1) {
      pick(entries[0].id);
      return;
    }
    openChoices(entries);
  };

  // вызывается из Rust: значение для текущего поля
  window.ariAutofillValue = value => {
    const field = fillField;
    fillField = null;
    if (field && typeof value === 'string') setValue(field, value);
  };

  // предложение запомнить пароль после отправки формы
  let savedFor = '';
  const findLogin = password => {
    const scope = password.form || document;
    const candidates = [...scope.querySelectorAll('input')].filter(input =>
      input !== password &&
      visible(input) &&
      ['text', 'email', 'tel', ''].includes((input.type || '').toLowerCase())
    );
    return candidates.find(input =>
      input.compareDocumentPosition(password) & Node.DOCUMENT_POSITION_FOLLOWING
    ) || candidates[0] || null;
  };

  const offerSave = password => {
    const login = findLogin(password);
    const passwordValue = password.value;
    if (!passwordValue) return;
    const key = passwordValue + '|' + (login ? login.value : '');
    if (key === savedFor) return;
    savedFor = key;
    // на странице всегда одно предложение: старое убираем
    const previous = document.getElementById('ari-save');
    if (previous) previous.remove();

    const host = location.hostname;
    const box = document.createElement('div');
    box.id = 'ari-save';
    const text = document.createElement('div');
    text.textContent = login && login.value
      ? `ari: запомнить пароль для ${host} (${login.value})?`
      : `ari: запомнить пароль для ${host}?`;
    const row = document.createElement('div');
    row.className = 'ari-save-row';
    const no = document.createElement('button');
    no.type = 'button';
    no.className = 'no';
    no.textContent = 'Не сейчас';
    const ok = document.createElement('button');
    ok.type = 'button';
    ok.className = 'ok';
    ok.textContent = 'Запомнить';
    const hide = () => box.remove();
    no.addEventListener('click', hide);
    ok.addEventListener('click', () => {
      if (window.ipc) {
        window.ipc.postMessage('remember ' + JSON.stringify({
          login: login ? login.value : '',
          password: passwordValue
        }));
      }
      hide();
    });
    row.append(no, ok);
    box.append(text, row);
    document.documentElement.append(box);
    setTimeout(() => { if (box.isConnected) box.remove(); }, 20000);
  };

  document.addEventListener('submit', event => {
    const form = event.target;
    if (!(form instanceof HTMLFormElement)) return;
    const password = [...form.querySelectorAll('input[type="password"]')].find(input => visible(input) && input.value);
    if (password) offerSave(password);
  }, true);
})();
