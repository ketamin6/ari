// Датчик цвета страницы для адаптивной темы.
// Здесь только чтение цвета: светлоту, контраст и палитру считает Rust.
(() => {
  if (window.top !== window) return;
  // свои страницы (сайдбар, меню, стартовая) цвет не сообщают
  if (location.hostname === 'ari.localhost') return;

  const opaque = value => value && value !== 'transparent' && value !== 'rgba(0, 0, 0, 0)';

  const report = () => {
    try {
      const body = getComputedStyle(document.body);
      const html = getComputedStyle(document.documentElement);
      const meta = document.querySelector('meta[name="theme-color"]');
      const color = opaque(body.backgroundColor)
        ? body.backgroundColor
        : opaque(html.backgroundColor)
          ? html.backgroundColor
          : meta && meta.content
            ? meta.content.trim()
            : '';
      // пустое значение тоже отправляем: Rust снимает старый оттенок
      if (window.ipc) window.ipc.postMessage('site-color ' + color.slice(0, 48));
    } catch {}
  };

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', report, { once: true });
  } else {
    report();
  }
  window.addEventListener('load', report, { once: true });
})();
