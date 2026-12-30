(() => {
  const $ = (selector, root = document) => root.querySelector(selector);
  const $$ = (selector, root = document) => Array.from(root.querySelectorAll(selector));
  function icons(root = document) {
    for (const el of $$('[data-i]', root)) {
      const code = window.PH?.[el.dataset.i];
      if (code) el.textContent = String.fromCodePoint(code);
      el.setAttribute('aria-hidden', 'true');
    }
  }
  icons();

  const page = document.documentElement;
  function refreshTheme() {
    const dark = page.dataset.theme === 'dark';
    $('meta[name="theme-color"]').content = dark ? '#0d0d10' : '#fafaf9';
    $('#theme').setAttribute('aria-label', dark ? 'Switch to light theme' : 'Switch to dark theme');
  }
  refreshTheme();
  $('#theme').onclick = () => {
    page.dataset.theme = page.dataset.theme === 'dark' ? 'light' : 'dark';
    try { localStorage.setItem('tc-theme', page.dataset.theme); } catch {}
    refreshTheme();
  };

  // Native screenshots are links even if scripts, the viewer or GitHub are unavailable.
  const viewer = $('#viewer');
  const magnify = $('#magnify');
  // A detail view keeps its parent tab selected so the gallery arrows still visit features.
  const details = {
    'agent-report': {
      tab: 'agents', src: 'assets/img/desktop/agent-report.webp',
      alt: 'The GitHub Actions subagent reports 12 passing tests in a read-only pane beside the main chat.',
      caption: 'Read the test report while the other two subagents keep working.'
    },
    'agent-gitlab': {
      tab: 'agents', src: 'assets/img/desktop/agent-gitlab.webp',
      alt: 'The GitLab subagent has checked eight jobs and is comparing retry timestamps for the last one.',
      caption: 'The GitLab subagent is checking the last of nine jobs.'
    },
    'agent-search': {
      tab: 'agents', src: 'assets/img/desktop/agent-search.webp',
      alt: 'The search subagent is testing mixed-case branch names and short commit hashes.',
      caption: 'The third subagent tests how the filters handle unusual searches.'
    },
    'agent-menu': {
      tab: 'agents', src: 'assets/img/desktop/agent-menu.webp',
      alt: 'The Agents menu lists two running tasks under Active and the finished GitHub Actions check under History.',
      caption: 'Open Agents to find running tasks and past reports.'
    },
    allowed: {
      tab: 'waiting', src: 'assets/img/desktop/allowed.webp',
      alt: 'Codex reports that all eight migration tests passed.',
      caption: 'The agent reports the test results back in the same chat.'
    }
  };
  const tasks = ['agent-report', 'agent-gitlab', 'agent-search'];
  const steps = {
    agents: ['Read a report →', 'agent-report'],
    'agent-report': ['Check progress →', 'agent-gitlab'],
    'agent-gitlab': ['Next subagent →', 'agent-search'],
    'agent-search': ['See all agents →', 'agent-menu'],
    'agent-menu': ['Back to tasks', 'agents'],
    chat: ['Try an approval →', 'waiting'],
    waiting: ['Allow once', 'allowed'],
    allowed: ['Replay', 'waiting']
  };
  let gallery;
  function zoom(on) {
    magnify.setAttribute('aria-pressed', String(on));
    magnify.setAttribute('aria-label', on ? 'Zoom out' : 'Zoom in');
  }
  function updateViewer() {
    const img = $('[data-image] img', gallery);
    const choice = $('.choices [aria-current]', gallery);
    const label = $('span', choice).firstChild.textContent;
    $('.viewer-tools span').textContent = (gallery.id === 'mobile' ? 'Android' : 'Desktop') + ' · ' + label;
    const preview = $('#magnify img');
    preview.alt = img.alt;
    preview.src = img.src;
    viewer.dataset.device = gallery.id;
    zoom(false);
    if (gallery.id === 'workspace' && innerWidth < 690) {
      // Fit the selected panel on phones. The rest of the capture is available by panning.
      const key = $('#demo').dataset.active;
      const center = key.startsWith('agent-') ? .83
        : { agents: .56, waiting: .64, allowed: .55, pipelines: .71, notebook: .48 }[key] || .49;
      const src = img.src;
      preview.decode().then(() => {
        if (viewer.open && preview.src === src) setZoom(false, center, .5);
      }).catch(() => {});
    }
  }
  function select(root, key) {
    const detail = root.id === 'workspace' && details[key];
    const link = $('.choices [data-shot="' + (detail?.tab || key) + '"]', root);
    const image = $('[data-image]', root);
    $('.choices [aria-current]', root).removeAttribute('aria-current');
    link.setAttribute('aria-current', 'true');
    image.href = detail?.src || link.href;
    // On phones the split view has a narrower chat column that fits the task list.
    const compact = $('source', image);
    if (compact) compact.srcset = key === 'agents' ? details['agent-report'].src : '';
    const img = $('img', image);
    img.alt = detail?.alt || link.dataset.alt;
    img.src = image.href;
    if (root.id === 'workspace') {
      const demo = $('#demo');
      demo.dataset.active = key;
      const index = tasks.indexOf(key);
      demo.classList.toggle('inspecting', index !== -1);
      if (index !== -1) {
        $('.agent-prev', demo).dataset.go = tasks[(index + tasks.length - 1) % tasks.length];
        $('.agent-next', demo).dataset.go = tasks[(index + 1) % tasks.length];
      }
      $('[data-caption-text]', root).textContent = detail?.caption || link.dataset.caption;
      const next = $('[data-next]', root);
      next.hidden = !steps[key];
      if (steps[key]) [next.textContent, next.dataset.go] = steps[key];
    }
    if (viewer.open) updateViewer();
  }
  function advance(root, by) {
    const links = $$('.choices a', root);
    const i = links.findIndex(a => a.hasAttribute('aria-current'));
    const link = links[(i + by + links.length) % links.length];
    select(root, link.dataset.shot);
    if (!viewer.open) link.focus({ preventScroll: true });
  }
  for (const root of $$('[data-gallery]')) {
    for (const link of $$('.choices a', root)) {
      link.onclick = event => {
        if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        select(root, link.dataset.shot);
      };
    }
    root.onkeydown = event => {
      if (event.ctrlKey || event.metaKey || event.altKey) return;
      if (root.id === 'workspace' && event.key === 'Escape' && $('#demo').dataset.active.startsWith('agent-')) {
        select(root, 'agents');
        $('[data-shot="agents"]', root).focus({ preventScroll: true });
      }
      if (root.id === 'workspace' && event.key === 'j') {
        select(root, 'waiting');
        $('[data-next]', root).focus();
      }
      if (event.key === 'ArrowRight' || event.key === 'ArrowLeft') {
        event.preventDefault();
        advance(root, event.key === 'ArrowRight' ? 1 : -1);
      }
    };
    for (const btn of $$('[data-go]', root)) {
      btn.onclick = () => {
        select(root, btn.dataset.go);
        if (btn.classList.contains('spot')) $('.choices [aria-current]', root).focus({ preventScroll: true });
      };
    }
    for (const trigger of $$('[data-zoom]', root)) {
      trigger.onclick = event => {
        if (event.ctrlKey || event.metaKey) return;
        if (!viewer.showModal) {
          if (trigger.tagName === 'BUTTON') location.href = $('[data-image]', root).href;
          return;
        }
        event.preventDefault();
        gallery = root;
        updateViewer();
        viewer.showModal();
      };
    }
  }
  $('#previous').onclick = () => advance(gallery, -1);
  $('#next').onclick = () => advance(gallery, 1);
  $('#close').onclick = () => viewer.close();
  viewer.onkeydown = event => {
    if (event.key === 'ArrowRight' || event.key === 'ArrowLeft') {
      event.preventDefault();
      advance(gallery, event.key === 'ArrowRight' ? 1 : -1);
    }
  };
  $('.viewer-scroll').onclick = event => {
    if (event.target === event.currentTarget) viewer.close();
  };
  function setZoom(on, x, y) {
    const scroll = magnify.parentElement;
    zoom(on);
    scroll.scrollLeft = x * magnify.offsetWidth - scroll.clientWidth / 2;
    scroll.scrollTop = y * magnify.offsetHeight - scroll.clientHeight / 2;
  }
  magnify.onclick = event => {
    const box = magnify.getBoundingClientRect();
    const x = event.detail ? (event.clientX - box.left) / box.width : .5;
    const y = event.detail ? (event.clientY - box.top) / box.height : .5;
    setZoom(magnify.getAttribute('aria-pressed') !== 'true', x, y);
  };

  const platform = navigator.userAgentData?.platform || navigator.platform;
  const ua = navigator.userAgent;
  const os = /Android/i.test(ua + platform) ? 'android'
    : /iPhone|iPod|iPad/.test(ua) || (/Mac/.test(platform) && navigator.maxTouchPoints > 1) ? null
    : /Win/.test(platform) ? 'win' : /Mac/.test(platform) ? 'mac' : /Linux/.test(platform) ? 'linux' : null;
  const tabs = $$('.tabs-os button');
  function chooseOS(tab) {
    for (const t of tabs) {
      const current = t === tab;
      t.setAttribute('aria-selected', String(current));
      t.tabIndex = current ? 0 : -1;
      document.getElementById(t.getAttribute('aria-controls')).hidden = !current;
    }
    for (const footer of $$('.inst-f')) {
      footer.hidden = footer.classList.contains('android') !== (tab.id === 'tab-android');
    }
  }
  tabs.forEach((tab, i) => {
    tab.onclick = () => chooseOS(tab);
    tab.onkeydown = event => {
      const index = { ArrowLeft: i - 1, ArrowRight: i + 1, Home: 0, End: tabs.length - 1 }[event.key];
      if (index === undefined) return;
      event.preventDefault();
      const target = tabs[(index + tabs.length) % tabs.length];
      chooseOS(target);
      target.focus();
    };
  });
  chooseOS($('#tab-' + os) || tabs[0]);
  if (os) {
    const tab = $('#tab-' + os);
    $('#download span').textContent = 'Download for ' + tab.lastChild.textContent.trim();
    $('#download i').dataset.i = $('i', tab).dataset.i;
    icons($('#download'));
    $('#download').onclick = () => chooseOS(tab);
  }
  const copy = $('.copy');
  let resetCopy;
  copy.onclick = async () => {
    const cmd = $('#cmd-mac');
    let copied = false;
    try {
      await navigator.clipboard.writeText(cmd.textContent);
      copied = true;
    } catch {
      const range = document.createRange();
      range.selectNodeContents(cmd);
      const selection = window.getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      try { copied = document.execCommand('copy'); } catch {}
    }
    $('span', copy).textContent = copied ? 'Copied' : 'Selected';
    clearTimeout(resetCopy);
    resetCopy = setTimeout(() => { $('span', copy).textContent = 'Copy'; }, 2000);
  };
  page.classList.remove('no-js');

  // Only link directly to a file when it exists in a published release.
  const repo = 'ilhamnadhif/ternarycode';
  async function latestRelease(project) {
    const path = project + '/releases/latest';
    const key = 'tc-site:' + path;
    try {
      const cached = JSON.parse(sessionStorage.getItem(key));
      if (cached && Date.now() - cached.at < 1800000) return cached.data;
    } catch {}
    const response = await fetch('https://api.github.com/repos/' + path);
    if (!response.ok) return;
    const { tag_name, assets } = await response.json();
    const data = { tag_name, assets: assets.map(({ name, size }) => ({ name, size })) };
    try { sessionStorage.setItem(key, JSON.stringify({ data, at: Date.now() })); } catch {}
    return data;
  }
  async function release(project, mobile) {
    // Static links to GitHub's release pages also work offline from the API.
    const data = await latestRelease(project).catch(() => null);
    if (!data?.assets?.length || !/^v\d+\.\d+\.\d+$/.test(data.tag_name)) return;
    const tag = data.tag_name;
    for (const label of $$(mobile ? '[data-mobile-version]' : '[data-version]')) label.textContent = tag;
    for (const anchor of $$(mobile ? '[data-apk]' : '[data-asset]')) {
      const name = mobile ? 'ternarycode-mobile-' + tag + '-universal.apk' : FILE[anchor.dataset.asset](tag.slice(1));
      const asset = data.assets.find(file => file.name === name && file.size > 0);
      if (!asset) continue;
      anchor.href = 'https://github.com/' + project + '/releases/download/' + tag + '/' + name;
      const size = $('[data-size]', anchor);
      if (size) size.append(' · ' + Math.ceil(asset.size / 1048576) + ' MB');
      if (mobile) $('[data-all-builds]').hidden = false;
    }
  }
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
  release(repo, false);
  release(repo + '-mobile', true);
})();
