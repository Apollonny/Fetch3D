(() => {
  const root = document.documentElement;
  root.classList.add('js');
  const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;

  // Opening a page always starts at the top. Back/forward keeps its place, and links to a #spot still jump there.
  try {
    const nav = performance.getEntriesByType('navigation')[0];
    if (!location.hash && (!nav || nav.type !== 'back_forward')) {
      // ...unless the visitor already started scrolling while the page was still loading.
      let moved = false;
      ['wheel', 'touchstart', 'keydown', 'pointerdown'].forEach((ev) => addEventListener(ev, () => { moved = true; }, { once: true, passive: true }));
      const top = () => { if (moved) return; scrollTo(0, 0); if (window.ivLenis) window.ivLenis.scrollTo(0, { immediate: true, force: true }); };
      top();
      addEventListener('DOMContentLoaded', top, { once: true });
      addEventListener('load', top, { once: true });
    }
  } catch (err) { /* older browsers: keep their default */ }

  const io = new IntersectionObserver((entries) => {
    entries.forEach((e) => {
      if (!e.isIntersecting) return;
      e.target.classList.add('is-in');
      io.unobserve(e.target);
    });
  // Any visible pixel starts the fade, so a long section (a product description) shows its top as soon as it
  // peeks in at the bottom of the screen and visitors can see there is more below.
  }, { rootMargin: '0px 0px 12% 0px', threshold: 0 });

  const counters = new IntersectionObserver((entries) => {
    entries.forEach((e) => {
      if (!e.isIntersecting) return;
      counters.unobserve(e.target);
      const el = e.target;
      const end = parseFloat(el.dataset.count);
      if (!isFinite(end) || reduce) return;
      const dec = (el.dataset.count.split('.')[1] || '').length;
      const t0 = performance.now();
      const dur = end >= 1000000 ? 1850 : 1200;
      const loc = document.documentElement.lang === 'tr' ? 'tr-TR' : 'en-US';
      el.textContent = (0).toLocaleString(loc, { minimumFractionDigits: dec, maximumFractionDigits: dec });
      const tick = (t) => {
        const k = Math.min(1, (t - t0) / dur);
        const v = end * (1 - Math.pow(1 - k, 4));
        const shown = k >= 1 ? end : Math.round(v);
        el.textContent = shown.toLocaleString(loc, { minimumFractionDigits: dec, maximumFractionDigits: dec });
        if (k < 1) requestAnimationFrame(tick);
      };
      requestAnimationFrame(tick);
    });
  }, { threshold: 0.25 });

  // Lenis is loaded as an ES module: the plain-script build leaks its internal names into the page,
  // and scripts SellAuth adds on the live store (chat, analytics) overwrite them, which crashed it.
  const smooth = () => {
    if (reduce) return;
    import('/_vendor/jsdelivr/npm/lenis@1.3.4/dist/lenis.mjs').then(({ default: Lenis }) => {
      // Inner scroll areas (dropdown lists, ticket messages, pop-ups, anything scrollable) keep their own mouse wheel.
      const lenis = new Lenis({
        autoRaf: true, lerp: 0.1, anchors: { offset: -110 }, allowNestedScroll: true,
        prevent: (node) => !!(node.closest && node.closest('.choices__list, [x-ref="messagesContainer"], [role="dialog"], .iv-dd, .iv-nav__panel')),
      });
      window.ivLenis = lenis;
      // SellAuth's modals lock scrolling by setting body overflow; follow that so the page doesn't move behind them.
      new MutationObserver(() => (document.body.style.overflow === 'hidden' ? lenis.stop() : lenis.start()))
        .observe(document.body, { attributes: true, attributeFilter: ['style'] });
    }).catch((err) => console.warn('Smooth scroll unavailable:', err));
  };

  // Orders delivered: the start number plus 61-81 orders for every day since the start date (Global settings).
  // Each day's amount comes from a hash of the date, so every visitor sees the same number at the same moment,
  // and today's orders are added gradually through the day (UTC), so the number keeps climbing like real sales.
  const ordersToday = () => {
    const els = document.querySelectorAll('[data-iv-orders]');
    const b = document.body.dataset;
    if (!els.length || !b.ivOrdersBase) return;
    const base = parseInt(b.ivOrdersBase.replace(/[^0-9]/g, ''), 10);
    const start = Date.parse(String(b.ivOrdersDate).trim() + 'T00:00:00Z');
    if (!isFinite(base) || !isFinite(start)) return;
    let lo = parseInt(b.ivOrdersMin, 10), hi = parseInt(b.ivOrdersMax, 10);
    if (!isFinite(lo) || lo < 0) lo = 61;
    if (!isFinite(hi) || hi < lo) hi = lo;
    const DAY = 864e5;
    const perDay = (t) => {
      let h = 2166136261;
      for (const c of 'orders|' + new Date(t).toISOString().slice(0, 10)) { h ^= c.charCodeAt(0); h = Math.imul(h, 16777619); }
      let x = (h += 0x6d2b79f5);
      x = Math.imul(x ^ (x >>> 15), x | 1);
      x ^= x + Math.imul(x ^ (x >>> 7), x | 61);
      return lo + Math.floor((((x ^ (x >>> 14)) >>> 0) / 4294967296) * (hi - lo + 1));
    };
    const now = Date.now();
    const days = Math.floor((now - start) / DAY);
    let total = base;
    if (days >= 0) {
      for (let i = 0; i < days && i < 36600; i++) total += perDay(start + i * DAY);
      total += Math.floor(perDay(start + days * DAY) * ((now - start - days * DAY) / DAY));
    }
    els.forEach((el) => { el.dataset.count = String(total); el.textContent = total.toLocaleString('en-US'); });
  };

  // Every startup step runs on its own, so one failing feature can never leave the page blank.
  const safe = (name, fn) => { try { fn(); } catch (err) { console.warn('[iv] ' + name + ' failed:', err); } };

  const boot = () => {
    safe('reveal', () => document.querySelectorAll('.iv-rv, .iv-steps').forEach((el) => io.observe(el)));
    safe('i18n', () => import('/assets/163277/i18n.js').catch(() => {}));
    safe('orders', ordersToday);
    safe('counters', () => document.querySelectorAll('[data-count]').forEach((el) => counters.observe(el)));
    safe('smooth scroll', smooth);
    // Background crowd in the hero: decorative, ~700KB on desktop. Fetched only once the page is set up, so the
    // stylesheet, fonts and the front characters get the connection to themselves first; they fade in when ready.
    safe('hero crowd', () => {
      document.querySelectorAll('.iv-hero__char img[data-src]').forEach((img) => {
        img.classList.add('is-pending');
        const show = () => img.classList.remove('is-pending');
        img.addEventListener('load', show, { once: true });
        img.addEventListener('error', show, { once: true });
        img.src = img.dataset.src;
        img.removeAttribute('data-src');
      });
    });
    // "Three steps" line fills with the scroll (see .is-scrub in iv.css). Browsers without CSS scroll
    // timelines get the same curve from here, computed only while the list is near the screen.
    safe('steps line', () => {
      if (reduce) return;
      const cssScrub = !!(window.CSS && CSS.supports && CSS.supports('animation-timeline: view()'));
      document.querySelectorAll('.iv-steps').forEach((list) => {
        const line = list.querySelector('.iv-steps__line');
        if (!line) return;
        list.classList.add('is-scrub');
        if (cssScrub) return;
        let raf = 0, near = false, last = -1;
        const set = () => {
          raf = 0;
          const r = line.getBoundingClientRect(), vh = innerHeight;
          const v = Math.round(Math.min(1, Math.max(0, (vh - r.top) / (vh / 2 + r.height / 2))) * 1000) / 1000;
          if (v !== last) { last = v; list.style.setProperty('--fill', v); }
        };
        const kick = () => { if (near && !raf) raf = requestAnimationFrame(set); };
        new IntersectionObserver(([e]) => { near = e.isIntersecting; if (near) kick(); }, { rootMargin: '200px 0px' }).observe(list);
        addEventListener('scroll', kick, { passive: true });
        addEventListener('resize', kick);
        set();
      });
    });
    // Reviews: the same order for everyone on a given day. Every day the last few move to the top (2 by default), and the
    // dates follow the position: 2 today, 4 yesterday, 7 the day before... (Global settings). The reviews page reads left to right.
    safe('reviews order', () => {
      const b = document.body.dataset;
      const sizes = String(b.ivRevDays || '2,4,7,11,16,22').split(',').map((x) => parseInt(x, 10)).filter((x) => x > 0);
      const step = parseInt(b.ivRevRotate, 10) || 0;
      const now = new Date();
      const dayNo = Math.floor(Date.UTC(now.getFullYear(), now.getMonth(), now.getDate()) / 864e5);
      const agoAt = (pos) => { let acc = 0; for (let d = 0; d < sizes.length; d++) { acc += sizes[d]; if (pos < acc) return d; } return sizes.length; };
      const order = (items) => { const n = items.length; const sh = n ? ((step * dayNo) % n + n) % n : 0; return items.map((_, i) => items[(i - sh + n) % n]); };
      const stamp = (el, pos) => { const t = el.querySelector('time[data-ago]'); if (t) t.dataset.ago = String(agoAt(pos)); };
      document.querySelectorAll('.iv-dgrid').forEach((grid) => {
        const cells = order([...grid.children]);
        cells.forEach((c, i) => { stamp(c, i); c.style.setProperty('--d', String(i % 3)); });
        let cols = 0;
        const lay = () => {
          const want = Math.max(1, Math.min(3, Math.floor((grid.clientWidth + 18) / 338)));
          if (want === cols) return;
          cols = want; grid.classList.add('is-cols'); grid.textContent = '';
          const holders = Array.from({ length: cols }, () => grid.appendChild(Object.assign(document.createElement('div'), { className: 'iv-dgrid__col' })));
          cells.forEach((c, i) => holders[i % cols].appendChild(c));
        };
        lay(); addEventListener('resize', lay);
      });
      document.querySelectorAll('.iv-revs').forEach((box) => {
        const rows = [...box.querySelectorAll('.iv-revs__row')];
        const list = order(rows.flatMap((r) => [...r.children].filter((c) => !c.hasAttribute('aria-hidden'))));
        list.forEach((c, i) => stamp(c, i));
        const per = Math.ceil(list.length / rows.length);
        rows.forEach((r, k) => {
          const part = list.slice(k * per, (k + 1) * per);
          r.textContent = '';
          part.forEach((c) => r.appendChild(c));
          part.forEach((c) => { const copy = c.cloneNode(true); copy.setAttribute('aria-hidden', 'true'); r.appendChild(copy); });
          r.style.setProperty('--t', part.length * 9 + 's');
        });
      });
    });
    // Announcement bar: the date of the latest update. It holds for N days (data-every), then jumps to that
    // day's date, counted from data-start, so every visitor sees the same date. Uses the visitor's own calendar day.
    safe('today', () => document.querySelectorAll('[data-iv-today]').forEach((t) => {
      const now = new Date();
      const today = Math.floor(Date.UTC(now.getFullYear(), now.getMonth(), now.getDate()) / 864e5);
      const every = Math.max(1, parseInt(t.dataset.every, 10) || 1);
      const m = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(String(t.dataset.start || '').trim());
      const start = m ? Math.floor(Date.UTC(+m[1], +m[2] - 1, +m[3]) / 864e5) : today;
      let shown = start + Math.floor((today - start) / every) * every;
      // Game update days (start/14 = every 14 days from start, start/month = first of that weekday each month):
      // the bar shows whichever is more recent: the every-N-days date above or the latest game update.
      const day = (y, mo, d) => Math.floor(Date.UTC(y, mo, d) / 864e5);
      let latest = -Infinity;
      String(t.dataset.games || '').split(',').forEach((rule) => {
        const [s, r] = rule.trim().split('/');
        const g = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(s || '');
        if (!g) return;
        const s0 = day(+g[1], +g[2] - 1, +g[3]);
        let hit;
        if (r === 'month') {
          const wd = new Date(s0 * 864e5).getUTCDay();
          const first = (y, mo) => { const d1 = day(y, mo, 1); return d1 + ((wd - new Date(d1 * 864e5).getUTCDay() + 7) % 7); };
          const y = now.getFullYear(), mo = now.getMonth();
          hit = first(y, mo); if (hit > today) hit = first(y, mo - 1);
        } else {
          const n = Math.max(1, parseInt(r, 10) || 14);
          hit = s0 + Math.floor((today - s0) / n) * n;
        }
        if (hit <= today && hit > latest) latest = hit;
      });
      if (latest > shown) shown = latest;
      const u = new Date(shown * 864e5);
      const d = new Date(u.getUTCFullYear(), u.getUTCMonth(), u.getUTCDate());
      t.textContent = d.getDate() + '. ' + new Intl.DateTimeFormat('en-GB', { month: 'short' }).format(d).replace('Sept', 'Sep');
      t.dateTime = u.toISOString().slice(0, 10);
      t.hidden = false;
    }));
    safe('review dates', () => {
      const fmt = new Intl.DateTimeFormat('en-GB', { day: 'numeric', month: 'short', year: 'numeric' });
      const now = new Date();
      document.querySelectorAll('time[data-ago]').forEach((t) => {
        const d = new Date(now.getFullYear(), now.getMonth(), now.getDate() - (parseInt(t.dataset.ago, 10) || 0));
        t.textContent = fmt.format(d).replace('Sept', 'Sep');
        t.dateTime = d.toISOString().slice(0, 10);
      });
    });

    // Phones: the floating Discord button hides while scrolling down or when the buy buttons are on screen.
    safe('discord float', () => {
      const f = document.querySelector('.iv-dfloat');
      if (!f || !matchMedia('(max-width: 760px)').matches) return;
      let lastY = scrollY, nearBuy = false, raf = 0;
      const ctas = document.querySelector('.iv-buy__ctas');
      if (ctas && 'IntersectionObserver' in window) new IntersectionObserver(([e]) => { nearBuy = e.isIntersecting; f.classList.toggle('is-away', nearBuy || f.classList.contains('is-away')); if (!nearBuy && scrollY < lastY + 1) f.classList.remove('is-away'); }, { rootMargin: '0px 0px 80px 0px' }).observe(ctas);
      addEventListener('scroll', () => {
        if (raf) return;
        raf = requestAnimationFrame(() => {
          raf = 0;
          const y = scrollY, dy = y - lastY;
          if (Math.abs(dy) < 6) return;
          f.classList.toggle('is-away', nearBuy || (dy > 0 && y > 200));
          lastY = y;
        });
      }, { passive: true });
    });

    const nav = document.querySelector('.iv-nav');
    if (nav) {
      const onScroll = () => nav.classList.toggle('is-scrolled', scrollY > 40);
      addEventListener('scroll', onScroll, { passive: true });
      onScroll();
    }

    // Prefetch internal pages on hover/touchstart so navigation feels instant.
    const prefetched = new Set([location.pathname]);
    const warm = (e) => {
      const a = e.target && e.target.closest ? e.target.closest('a[href^="/"]') : null;
      if (!a) return;
      const href = a.getAttribute('href').split('#')[0].split('?')[0];
      if (!href || prefetched.has(href) || href.startsWith('/assets/') || href.startsWith('/_vendor/')) return;
      prefetched.add(href);
      const l = document.createElement('link');
      l.rel = 'prefetch';
      l.as = 'document';
      l.href = href;
      document.head.appendChild(l);
    };
    document.addEventListener('pointerenter', warm, true);
    document.addEventListener('touchstart', warm, { passive: true, capture: true });

    // Some browsers drop autoplay after tab switches or power saving; nudge the hero video back on.
    document.querySelectorAll('video.iv-hero__video[src]').forEach((v) => {
      v.muted = true;
      const play = () => v.play().catch(() => {});
      play();
      v.addEventListener('pause', () => { if (!document.hidden) play(); });
      document.addEventListener('visibilitychange', () => { if (!document.hidden) play(); });
    });

    if ('IntersectionObserver' in window) {
      const offIo = new IntersectionObserver((entries) => entries.forEach((e) => e.target.classList.toggle('is-off', !e.isIntersecting)));
      document.querySelectorAll('.iv-hero, .iv-revs').forEach((el) => offIo.observe(el));
    }

    // The pointer only ever writes two custom properties; CSS turns them into transforms.
    const stage = document.querySelector('[data-parallax]');
    if (stage && !reduce && matchMedia('(pointer: fine)').matches) {
      const movers = stage.querySelectorAll('.iv-hero__char');
      let raf = 0, x = 0, y = 0;
      addEventListener('pointermove', (ev) => {
        x = ev.clientX / innerWidth - 0.5;
        y = ev.clientY / innerHeight - 0.5;
        if (raf || stage.classList.contains('is-off')) return;
        raf = requestAnimationFrame(() => {
          const px = x.toFixed(3), py = y.toFixed(3);
          movers.forEach((el) => { el.style.setProperty('--px', px); el.style.setProperty('--py', py); });
          raf = 0;
        });
      }, { passive: true });
    }
  };

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', boot);
  else boot();
})();
