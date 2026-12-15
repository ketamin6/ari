// Общий такт анимации: каждый слой стоит не с нуля, а на текущей фазе
// по часам, поэтому сайдбар, экран и меню всегда рисуют один и тот же кадр.
(() => {
  // только фон и узор: у шара и элементов свой такт
  const names = new Set(['ari-warm', 'ari-cool', 'ari-sheen', 'ari-glow', 'ari-pattern-drift']);
  const sync = () => {
    const now = Date.now();
    for (const anim of document.getAnimations()) {
      if (names.has(anim.animationName)) anim.currentTime = now;
    }
  };
  sync();
  // смена темы перезапускает анимации, а скрытое вебвью WebView2 замирает:
  // каждый кадр подтягиваем отставшие обратно к общим часам
  const watch = () => {
    const now = Date.now();
    for (const anim of document.getAnimations()) {
      if (names.has(anim.animationName) && Math.abs(anim.currentTime - now) > 100) anim.currentTime = now;
    }
    requestAnimationFrame(watch);
  };
  requestAnimationFrame(watch);
  new MutationObserver(sync).observe(document.documentElement, {
    attributes: true,
    attributeFilter: ['data-theme'],
  });
  document.addEventListener('visibilitychange', () => {
    if (!document.hidden) sync();
  });
})();
