/* TernaryCode landing page interactions: icons, theme toggle, interactive workspace showcase,
   live release assets + GitHub stars, OS-aware install & shortcuts, animated lattice, reveals. */
(() => {
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => [...r.querySelectorAll(s)];
  const REPO = 'ilhamnadhif/ternarycode';
  const GH = `https://github.com/${REPO}`;
  const PH = window.PH || {};
  const store = {
    get(k) { try { return JSON.parse(sessionStorage.getItem(k)); } catch { return null; } },
    set(k, v) { try { sessionStorage.setItem(k, JSON.stringify(v)); } catch {} },
  };

  /* ---------------------------------------------------------- Phosphor icons */
  window.fillIcons = (root = document) => $$('[data-i]', root).forEach(el => {
    const cp = PH[el.dataset.i];
    if (cp) el.textContent = String.fromCodePoint(cp);
  });
  fillIcons();

  /* ---------------------------------------------------------- agent logos */
  if (typeof LOGO === 'object') {
    $$('[data-logo]').forEach(el => {
      if (LOGO[el.dataset.logo]) el.innerHTML = LOGO[el.dataset.logo](14);
    });
  }

  /* ---------------------------------------------------------- nav glass */
  const nav = $('#nav');
  const onScroll = () => nav.classList.toggle('solid', scrollY > 8);
  addEventListener('scroll', onScroll, { passive: true });
  onScroll();

  /* ---------------------------------------------------------- theme toggle */
  const themeMeta = $('meta[name="theme-color"]');
  function syncThemeMeta() {
    const t = document.documentElement.dataset.theme === 'light' ? 'light' : 'dark';
    if (themeMeta) themeMeta.content = t === 'light' ? '#fafafb' : '#08080a';
  }
  syncThemeMeta();
  const themeBtn = $('#theme-toggle');
  if (themeBtn) {
    themeBtn.addEventListener('click', () => {
      const next = document.documentElement.dataset.theme === 'light' ? 'dark' : 'light';
      document.documentElement.dataset.theme = next;
      try { localStorage.setItem('tc-theme', next); } catch {}
      syncThemeMeta();
      if (window.tcDemo && window.tcDemo.redraw) window.tcDemo.redraw();
    });
  }

  /* ---------------------------------------------------------- visitor OS */
  const ua = navigator.userAgent;
  const plat = (navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || '';
  const OS = /Win/i.test(plat) || /Windows/.test(ua) ? 'win'
    : /Mac|iPhone|iPad|iPod/i.test(plat) || /Mac OS X|iPhone|iPad/.test(ua) ? 'mac'
    : /Linux|X11|CrOS/i.test(plat) || /Linux|X11/.test(ua) ? (/Android/.test(ua) ? 'mac' : 'linux') : 'mac';
  const NAME = { mac: 'macOS', win: 'Windows', linux: 'Linux' };
  const OS_IC = { mac: 'apple-logo', win: 'windows-logo', linux: 'linux-logo' };

  /* ---------------------------------------------------------- interactive workspace showcase */
  const SHOWCASE = {
    inbox: {
      img: 'assets/img/inbox.webp',
      alt: 'TernaryCode Inbox listing agents waiting for approval oldest first with Approve and Reject actions',
      title: 'Real hook status, oldest waiting first.',
      desc: 'Agents report permissions, questions, and completions through native hooks. Press <span data-k="jump"><kbd>⌘</kbd><kbd>J</kbd></span> to jump anywhere and <kbd>↵</kbd> to approve.',
      pills: ['Native agent hooks', 'Zero guesswork', 'Smart Dock badge'],
    },
    changes: {
      img: 'assets/img/changes.webp',
      alt: 'Changes panel showing modified files, inline diff, and 1-click Commit and PR workflow beside the agent',
      title: 'Review diffs, fix failing CI, and resolve conflicts.',
      desc: 'Inspect every file touched beside the agent, commit & open PRs with <span data-k="commit"><kbd>⇧</kbd><kbd>⌘</kbd><kbd>C</kbd></span>, or pull failing CI logs and merge conflict hunks straight into your agent.',
      pills: ['1-click Commit & PR', 'Fix failing CI logs', 'AI conflict resolver'],
    },
    services: {
      img: 'assets/img/services.webp',
      alt: 'Services panel running web and api dev services with auto-port isolation, live logs, and top-bar preview chip',
      title: 'Isolated dev services per worktree, zero port clashes.',
      desc: 'Define <code class="mono">[services]</code> in <code class="mono">.ternarycode.toml</code> behind a SHA-256 trust gate. Watch live logs, open in the built-in browser, or send error logs straight to your agent.',
      pills: ['Auto port offset', 'SHA-256 trust gate', 'Send logs to Agent'],
    },
    files: {
      img: 'assets/img/files.webp',
      alt: 'Built-in code editor with file tree, highlighted selection, Ask Agent pill, and inline composer strip',
      title: 'LSP-powered editor with inline Ask Agent.',
      desc: 'Highlight any lines to open <b>Ask Agent</b> inline with exact file and line range context, collapse the file tree anytime, or preview PDFs, CSVs, and Office docs natively.',
      pills: ['Selection → Ask Agent', 'Built-in LSP', 'Collapsible file tree'],
    },
    palette: {
      img: 'assets/img/palette.webp',
      alt: 'Command palette open on the Prompts scope with project templates, built-in prompts, and live preview',
      title: 'Reusable prompt library right inside ⌘K.',
      desc: 'Type <kbd>/</kbd> in <span data-k="palette"><kbd>⌘</kbd><kbd>K</kbd></span> to browse built-in, custom, and repo <code class="mono">[[prompts]]</code> templates with live preview — <kbd>↵</kbd> sends, <kbd>⇧↵</kbd> inserts.',
      pills: ['Repo [[prompts]]', 'Full Settings CRUD', 'Instant ⌘K / search'],
    },
    overview: {
      img: 'assets/img/overview.webp',
      alt: 'Overview grid showing live interactive terminals for multiple projects side by side',
      title: 'Every project, live terminals side by side.',
      desc: 'Every tile in <span data-k="overview"><kbd>⌘</kbd><kbd>0</kbd></span> is a real interactive terminal, not a screenshot. Shells stay dormant until opened, so twenty projects launch as fast as one.',
      pills: ['Live interactive tiles', 'Lazy shell startup', 'Stable ⌘1–9 order'],
    },
  };

  const scTabs = $$('.sc-tabs [role="tab"]');
  const scImg = $('#sc-img');
  const scTitle = $('#sc-title');
  const scDesc = $('#sc-desc');
  const scPills = $('#sc-pills');
  let scTimer = 0;

  function selectShowcase(key) {
    const item = SHOWCASE[key];
    if (!item || !scImg) return;
    scTabs.forEach(t => {
      const on = t.dataset.sc === key;
      t.setAttribute('aria-selected', String(on));
      t.tabIndex = on ? 0 : -1;
    });
    if (scImg.getAttribute('src') !== item.img) {
      scImg.classList.add('swap');
      clearTimeout(scTimer);
      scTimer = setTimeout(() => {
        scImg.src = item.img;
        scImg.alt = item.alt;
        scImg.onload = () => scImg.classList.remove('swap');
        if (scImg.complete) scImg.classList.remove('swap');
      }, 90);
    }
    scTitle.textContent = item.title;
    scDesc.innerHTML = item.desc;
    scPills.innerHTML = item.pills.map(p => `<span>${p}</span>`).join('');
    applyInlineKeys();
  }
  scTabs.forEach((t, i) => {
    t.addEventListener('click', () => selectShowcase(t.dataset.sc));
    t.addEventListener('keydown', e => {
      if (e.key !== 'ArrowRight' && e.key !== 'ArrowLeft') return;
      const n = scTabs[(i + (e.key === 'ArrowRight' ? 1 : scTabs.length - 1)) % scTabs.length];
      n.focus(); n.click();
    });
  });

  /* ---------------------------------------------------------- latest release & GitHub stars */
  const FALLBACK = '0.3.44';
  const FILE = {
    'dmg': v => `TernaryCode-${v}.dmg`,
    'win-setup': v => `TernaryCode-${v}-windows-x64-setup.exe`,
    'win-zip': v => `TernaryCode-${v}-windows-x64.zip`,
    'deb-x64': v => `TernaryCode-${v}-linux-amd64.deb`,
    'deb-arm': v => `TernaryCode-${v}-linux-arm64.deb`,
    'rpm-x64': v => `TernaryCode-${v}-linux-x86_64.rpm`,
    'rpm-arm': v => `TernaryCode-${v}-linux-aarch64.rpm`,
    'appimage-x64': v => `TernaryCode-${v}-linux-x86_64.AppImage`,
    'appimage-arm': v => `TernaryCode-${v}-linux-aarch64.AppImage`,
    'tar-x64': v => `TernaryCode-${v}-linux-x86_64.tar.gz`,
    'tar-arm': v => `TernaryCode-${v}-linux-aarch64.tar.gz`,
  };
  const mb = n => `${Math.max(1, Math.round(n / 1048576))} MB`;
  $$('[data-size]').forEach(el => { el.dataset.base = el.textContent; });
  let winDirect = '';

  function setCta() {
    $$('#cta-os-ic, [data-os-ic]').forEach(ic => { ic.dataset.i = OS_IC[OS]; fillIcons(ic.parentElement); });
    $$('#cta-main, [data-cta-main]').forEach(a => {
      $('span', a).textContent = `Download for ${NAME[OS]}`;
      a.href = OS === 'win' && winDirect ? winDirect : '#install';
      a.dataset.os = OS;
    });
  }

  function applyRelease(v, sizes) {
    $$('[data-version]').forEach(el => { el.textContent = v; });
    $$('[data-release-link]').forEach(a => { a.href = sizes ? `${GH}/releases/tag/v${v}` : `${GH}/releases/latest`; });
    $$('[data-asset]').forEach(a => {
      const name = FILE[a.dataset.asset](v);
      const known = Boolean(sizes && name in sizes);
      a.href = known ? `${GH}/releases/download/v${v}/${name}` : `${GH}/releases/latest`;
      const s = $('[data-size]', a);
      if (s && known && sizes[name]) s.textContent = `${s.dataset.base} · ${mb(sizes[name])}`;
    });
    const winEl = $('[data-asset="win-setup"]');
    winDirect = sizes && winEl && winEl.href.includes('/releases/download/') ? winEl.href : '';
    setCta();
  }

  const cachedRel = store.get('tc-release-v2');
  applyRelease(cachedRel ? cachedRel.v : FALLBACK, cachedRel ? cachedRel.sizes : null);
  if (!cachedRel || Date.now() - cachedRel.at > 30 * 60 * 1000) {
    fetch(`https://api.github.com/repos/${REPO}/releases/latest`, { headers: { Accept: 'application/vnd.github+json' } })
      .then(r => (r.ok ? r.json() : null))
      .then(j => {
        if (!j || !j.tag_name) return;
        const v = String(j.tag_name).replace(/^v/, '');
        const sizes = {};
        (j.assets || []).forEach(a => { sizes[a.name] = a.size; });
        store.set('tc-release-v2', { v, sizes, at: Date.now() });
        applyRelease(v, sizes);
      })
      .catch(() => {});
  }

  // Optional live GitHub star badge
  const starsEl = $('#gh-stars');
  const fmtStars = n => (n >= 1000 ? `${(n / 1000).toFixed(n >= 10000 ? 0 : 1)}k` : String(n));
  const cachedRepo = store.get('tc-repo-stars');
  if (cachedRepo && cachedRepo.n > 0 && starsEl) { starsEl.textContent = fmtStars(cachedRepo.n); starsEl.hidden = false; }
  if (!cachedRepo || Date.now() - cachedRepo.at > 60 * 60 * 1000) {
    fetch(`https://api.github.com/repos/${REPO}`, { headers: { Accept: 'application/vnd.github+json' } })
      .then(r => (r.ok ? r.json() : null))
      .then(j => {
        if (!j || typeof j.stargazers_count !== 'number') return;
        store.set('tc-repo-stars', { n: j.stargazers_count, at: Date.now() });
        if (j.stargazers_count > 0 && starsEl) { starsEl.textContent = fmtStars(j.stargazers_count); starsEl.hidden = false; }
      })
      .catch(() => {});
  }

  const note = $('#cta-note');
  if (note && OS !== 'mac') {
    const others = ['mac', 'win', 'linux'].filter(o => o !== OS);
    note.innerHTML = `Free &amp; MIT open source · also for <a href="#install" data-os-link="${others[0]}">${NAME[others[0]]}</a> &amp; <a href="#install" data-os-link="${others[1]}">${NAME[others[1]]}</a> · Bring your own subscriptions`;
  }

  /* ---------------------------------------------------------- install tabs */
  const osTabs = $$('.tabs-os [role="tab"]');
  function selectOsTab(os) {
    osTabs.forEach(t => {
      const on = t.id === `tab-${os}`;
      t.setAttribute('aria-selected', String(on));
      t.tabIndex = on ? 0 : -1;
      $(`#${t.getAttribute('aria-controls')}`).hidden = !on;
    });
  }
  osTabs.forEach((t, i) => {
    t.addEventListener('click', () => selectOsTab(t.id.slice(4)));
    t.addEventListener('keydown', e => {
      if (e.key !== 'ArrowRight' && e.key !== 'ArrowLeft') return;
      const n = osTabs[(i + (e.key === 'ArrowRight' ? 1 : osTabs.length - 1)) % osTabs.length];
      n.focus(); n.click();
    });
  });
  selectOsTab(OS);
  document.addEventListener('click', e => {
    const a = e.target.closest('[data-os-link], #cta-main, [data-cta-main], [data-dl-nav]');
    if (!a) return;
    const os = a.dataset.osLink || a.dataset.os || OS;
    if (a.getAttribute('href') === '#install') selectOsTab(os);
  });

  /* ---------------------------------------------------------- copy buttons */
  $$('[data-copy]').forEach(b => b.addEventListener('click', async () => {
    const text = $(`#${b.dataset.copy}`).textContent.trim();
    let ok = false;
    try { await navigator.clipboard.writeText(text); ok = true; } catch {
      const r = document.createRange(); r.selectNodeContents($(`#${b.dataset.copy}`));
      const s = getSelection(); s.removeAllRanges(); s.addRange(r);
      try { ok = document.execCommand('copy'); } catch { ok = false; }
    }
    const label = $('span', b), icon = $('.ic', b);
    label.textContent = ok ? 'Copied' : 'Select';
    icon.dataset.i = ok ? 'check' : 'copy'; fillIcons(b);
    b.classList.toggle('ok', ok);
    clearTimeout(b._t);
    b._t = setTimeout(() => { label.textContent = 'Copy'; icon.dataset.i = 'copy'; fillIcons(b); b.classList.remove('ok'); }, 1800);
  }));

  /* ---------------------------------------------------------- keyboard shortcuts */
  const KEYS = [
    ['<b>Command palette</b> · prompt library', ['⌘K', '/'], ['Ctrl+Shift+K', '/']],
    ['<b>Next waiting agent</b> · back', ['⌘J', '⇧⌘J'], ['Ctrl+Shift+J', 'Ctrl+Alt+J']],
    ['Run an agent', ['⇧⌘A'], ['Ctrl+Shift+A']],
    ['Overview grid', ['⌘0'], ['Ctrl+Shift+0']],
    ['Changes · Files · Browser', ['⇧⌘R', '⌘E', '⇧⌘B'], ['Ctrl+Shift+R', 'Ctrl+Shift+Y', 'Ctrl+Shift+Alt+B']],
    ['Toggle panel · maximize panel', ['⇧⌘L', '⇧⌘E'], ['Ctrl+Shift+L', 'Ctrl+Alt+E']],
    ['Commit, push &amp; pull request', ['⇧⌘C'], ['Ctrl+Shift+Alt+C']],
    ['New tab · split right · split down', ['⌘T', '⌘D', '⇧⌘D'], ['Ctrl+Shift+T', 'Ctrl+Shift+D', 'Ctrl+Shift+E']],
    ['Find · find in every pane', ['⌘F', '⇧⌘F'], ['Ctrl+Shift+F', 'Ctrl+Shift+G']],
    ['Zen mode (terminals only)', ['⌥⌘Z'], ['Ctrl+Alt+Z']],
  ];
  const INLINE = {
    jump: ['⌘J', 'Ctrl+Shift+J'], palette: ['⌘K', 'Ctrl+Shift+K'],
    overview: ['⌘0', 'Ctrl+Shift+0'], commit: ['⇧⌘C', 'Ctrl+Shift+Alt+C'], zen: ['⌥⌘Z', 'Ctrl+Alt+Z'],
  };
  const split = c => (c.includes('+') ? c.split('+') : (c.match(/^[⌘⇧⌥⌃]+/) || [''])[0].split('').concat(c.replace(/^[⌘⇧⌥⌃]+/, '')).filter(Boolean));
  const caps = combo => `<span class="kc">${split(combo).map(k => `<kbd>${k}</kbd>`).join('')}</span>`;
  const combos = list => list.map(caps).join('<span class="kdot">·</span>');
  let keysOs = OS === 'mac' ? 'mac' : 'pc';

  function applyInlineKeys() {
    const col = keysOs === 'mac' ? 0 : 1;
    $$('[data-k]').forEach(el => {
      const k = INLINE[el.dataset.k];
      if (k) el.innerHTML = caps(k[col]);
    });
  }
  function drawKeys() {
    const col = keysOs === 'mac' ? 1 : 2;
    const grid = $('#keygrid');
    if (grid) grid.innerHTML = KEYS.map(k => `<div class="krow"><span>${k[0]}</span><span class="kk">${combos(k[col])}</span></div>`).join('');
    const kn = $('#keys-note');
    if (kn) {
      kn.innerHTML = keysOs === 'mac'
        ? 'Press <kbd>⌘</kbd><kbd>K</kbd> anytime to search all commands.'
        : '<kbd>Ctrl</kbd><kbd>C</kbd> stays free for terminals; <kbd>Ctrl</kbd><kbd>Shift</kbd><kbd>K</kbd> lists all commands.';
    }
    $$('.seg-os button').forEach(b => b.setAttribute('aria-pressed', String(b.dataset.keys === keysOs)));
    applyInlineKeys();
  }
  $$('.seg-os button').forEach(b => b.addEventListener('click', () => { keysOs = b.dataset.keys; drawKeys(); }));
  drawKeys();

  /* ---------------------------------------------------------- lattice field */
  const GLYPH_RUN = { 2: 0, 4: .3, 8: .6, 3: 1.2, 5: 1.5 };
  function lattice(field, n, avoid) {
    if (!field) return;
    const W = field.clientWidth, H = field.clientHeight, step = 24;
    const cols = Math.floor(W / 2 / step);
    const used = [];
    const kinds = ['run', 'run', 'wait', 'run', 'done', 'run', 'wait', 'run'];
    let tries = 0;
    field.querySelectorAll('.glyph').forEach(g => g.remove());
    for (let i = 0; i < n && tries < 360; tries++) {
      const cx = (Math.floor(Math.random() * (cols * 2 - 2)) - cols + 1);
      const cy = 1 + Math.floor(Math.random() * Math.max(1, Math.floor(H / step) - 4));
      const x = W / 2 + cx * step, y = 12 + cy * step;
      if (x < 16 || x + 64 > W || y + 64 > H) continue;
      if (avoid && avoid(x, y, W, H)) continue;
      if (used.some(([ux, uy]) => Math.abs(ux - x) < 150 && Math.abs(uy - y) < 110)) continue;
      used.push([x, y]);
      const g = document.createElement('span');
      const k = kinds[i % kinds.length];
      g.className = `glyph ${k}`;
      g.style.cssText = `left:${x - 1.5}px;top:${y - 1.5}px;--c:var(--${k})`;
      g.innerHTML = '<b></b>'.repeat(9);
      const off = Math.random() * 2.4, base = k === 'run' ? GLYPH_RUN : {};
      [...g.children].forEach((d, j) => { if (base[j + 1] !== undefined) d.style.animationDelay = `${base[j + 1] - off}s`; });
      field.appendChild(g);
      i++;
    }
  }
  const drawFields = () => {
    const small = innerWidth < 760;
    lattice($('#field-hero'), small ? 2 : 8, small ? (x, y) => y > 140 : (x, y, W) => Math.abs(x + 25 - W / 2) < Math.min(460, W * .36) || y > 540);
    lattice($('#field-final'), small ? 0 : 6, (x, y, W, H) => Math.abs(x + 25 - W / 2) < Math.min(360, W * .3) && Math.abs(y - H / 2) < 220);
  };
  drawFields();
  let lastW = innerWidth;
  addEventListener('resize', () => { if (Math.abs(innerWidth - lastW) > 80) { lastW = innerWidth; drawFields(); } });

  /* ---------------------------------------------------------- reveal on scroll (pre-triggers 220px early, never blank) */
  const revealAll = () => {
    const h = innerHeight + 220;
    $$('.rv:not(.in)').forEach(el => {
      if (el.getBoundingClientRect().top < h) el.classList.add('in');
    });
  };
  if ('IntersectionObserver' in window) {
    const io = new IntersectionObserver(es => es.forEach(e => {
      if (e.isIntersecting) { e.target.classList.add('in'); io.unobserve(e.target); }
    }), { rootMargin: '220px 0px 220px 0px', threshold: 0.01 });
    $$('.rv').forEach(el => io.observe(el));
    addEventListener('scroll', revealAll, { passive: true });
    addEventListener('hashchange', () => setTimeout(revealAll, 40));
    revealAll();
  } else {
    $$('.rv').forEach(el => el.classList.add('in'));
  }

  /* ---------------------------------------------------------- demo replay */
  const rp = $('#demo-replay');
  if (rp) rp.addEventListener('click', () => window.tcDemo && window.tcDemo.replay());
})();
