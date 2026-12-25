(() => {
  const ICON_PATHS = {
    translate: '<path d="M2.5 4h6"/><path d="M5.5 2.5V4"/><path d="M7.5 4c-.5 2.6-2.1 4.8-4.5 6"/><path d="M3.6 6.2c.9 1.9 2.4 3.3 4.4 4.1"/><path d="M8.5 13l2.2-5.6L13 13"/><path d="M9.2 11.2h3"/>',
    download: '<path d="M8 2.8v6.4"/><path d="m5.4 6.8 2.6 2.6 2.6-2.6"/><path d="M3 11.4v1.2a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1v-1.2"/>',
    refresh: '<path d="M13.4 8a5.4 5.4 0 1 1-1.58-3.82"/><path d="M13.4 2.6v3.2h-3.2"/>',
    folderOpen: '<path d="M4.4 9.3 5.4 7.4A1.3 1.3 0 0 1 6.6 6.7h6.7a1.3 1.3 0 0 1 1.27 1.67l-1.03 4a1.3 1.3 0 0 1-1.27.93H2.7a1.3 1.3 0 0 1-1.3-1.3V3.3a1.3 1.3 0 0 1 1.3-1.3h2.6a1.3 1.3 0 0 1 1.1.6l.5.8a1.3 1.3 0 0 0 1.1.6h2.9a1.3 1.3 0 0 1 1.3 1.3v1.3"/>',
    restore: '<path d="M2.6 8a5.4 5.4 0 1 0 1.58-3.82"/><path d="M2.6 2.6v3.2h3.2"/>',
    info: '<circle cx="8" cy="8" r="6"/><path d="M8 7.3v3.4"/><path d="M8 5.1v.1"/>'
  };

  function icon(name, size) {
    return `<svg width="${size}" height="${size}" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICON_PATHS[name] || ''}</svg>`;
  }

  const content = document.getElementById('content');
  const heroIcon = document.getElementById('hero-icon');
  const heroSubtitle = document.getElementById('hero-subtitle');
  const heroTrailing = document.getElementById('hero-trailing');
  const actionIcon = document.getElementById('action-icon');
  const actionTitle = document.getElementById('action-title');
  const actionSubtitle = document.getElementById('action-subtitle');
  const btnFolder = document.getElementById('btn-folder');
  const btnRestore = document.getElementById('btn-restore');
  const btnInstall = document.getElementById('btn-install');
  const btnRefresh = document.getElementById('btn-refresh');
  const infoRows = document.getElementById('info-rows');
  const toast = document.getElementById('toast');

  heroIcon.innerHTML = icon('translate', 24);
  actionIcon.innerHTML = icon('download', 22);
  btnFolder.innerHTML = icon('folderOpen', 16);
  btnFolder.title = '打开 Randomizer 4 模组文件夹';

  const state = {
    loaded: false,
    mod_found: false,
    installed: false,
    language_exists: false,
    other_language: false,
    backup_exists: false,
    status: '',
    tone: '',
    subtitle: '',
    mod_dir: '',
    entries: 0,
    version: ''
  };
  let busy = false;
  let toastTimer = null;
  let refreshSeq = 0;
  let initialScrollSettled = false;

  function invoke(action, payload) {
    return window.km.invoke(action, payload || {}).catch((e) => ({ error: String(e) }));
  }

  function showToast(message, isError) {
    if (!message) return;
    toast.innerHTML = '';
    const inner = document.createElement('div');
    inner.className = 'toast-inner';
    inner.textContent = message;
    toast.appendChild(inner);
    toast.classList.toggle('error', !!isError);
    toast.hidden = false;
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => {
      toast.hidden = true;
      toastTimer = null;
    }, 3600);
  }

  function renderHero() {
    heroSubtitle.textContent = state.subtitle || '';
    heroTrailing.innerHTML = '';
    if (!state.loaded) return;
    const tone = ['success', 'warning', 'accent', 'danger'].includes(state.tone) ? state.tone : 'default';
    const badge = document.createElement('span');
    badge.className = `badge tone-${tone}`;
    badge.textContent = state.status || '';
    heroTrailing.appendChild(badge);
  }

  function renderAction() {
    btnRefresh.innerHTML = icon('refresh', 14) + '<span>刷新</span>';
    btnRestore.innerHTML = icon('restore', 15) + '<span>恢复英文</span>';

    if (!state.mod_found) {
      actionTitle.textContent = '等待安装 Randomizer 4';
      actionSubtitle.textContent = '未检测到 Mods\\Randomizer 4\\RandomizerMod.dll，请先在模组页安装 Randomizer 4';
      btnInstall.textContent = '安装汉化';
      btnInstall.disabled = busy || !state.loaded;
      btnRestore.hidden = true;
      btnFolder.disabled = true;
      return;
    }

    btnFolder.disabled = false;
    if (state.installed) {
      actionTitle.textContent = '中文汉化已安装';
      actionSubtitle.textContent = '重启游戏后进入 Randomizer 4 菜单即可看到中文界面';
      btnInstall.textContent = '安装汉化';
      btnRestore.hidden = false;
      btnRestore.disabled = busy;
    } else if (state.other_language) {
      actionTitle.textContent = '安装中文汉化';
      actionSubtitle.textContent = '会自动把现有的 language.json 备份为 language.json.km-bak';
      btnInstall.textContent = '安装汉化';
      btnRestore.hidden = true;
    } else if (state.backup_exists) {
      actionTitle.textContent = '安装中文汉化';
      actionSubtitle.textContent = '已保留原版备份，可随时通过「恢复英文」还原';
      btnInstall.textContent = '安装汉化';
      btnRestore.hidden = false;
      btnRestore.disabled = busy;
    } else {
      actionTitle.textContent = '安装中文汉化';
      actionSubtitle.textContent = '把中文 language.json 写入 Randomizer 4 模组目录';
      btnInstall.textContent = '安装汉化';
      btnRestore.hidden = true;
    }
    btnInstall.disabled = busy;
  }

  function addInfoRow(label, value, valueClass, mono) {
    const rowEl = document.createElement('div');
    rowEl.className = 'info-row';
    const labelEl = document.createElement('div');
    labelEl.className = 'info-label';
    labelEl.textContent = label;
    const valueEl = document.createElement('div');
    valueEl.className = 'info-value' + (valueClass ? ' ' + valueClass : '') + (mono ? ' mono' : '');
    valueEl.textContent = value;
    valueEl.title = value;
    rowEl.append(labelEl, valueEl);
    infoRows.appendChild(rowEl);
  }

  function renderInfo() {
    infoRows.innerHTML = '';
    const statusClass = state.tone === 'success' ? 'ok' : (state.tone === 'warning' ? 'warn' : 'muted');
    addInfoRow('当前状态', state.status || '—', statusClass, false);
    addInfoRow('词条数量', state.entries ? `${state.entries} 条` : '—', '', false);
    addInfoRow('安装目录', state.mod_dir || '未检测到', state.mod_dir ? '' : 'muted', true);
    addInfoRow('原版备份', state.backup_exists ? '有（language.json.km-bak）' : '无', state.backup_exists ? 'ok' : 'muted', false);
    addInfoRow('汉化版本', state.version ? `v${state.version}` : '—', 'muted', false);
  }

  function render() {
    renderHero();
    renderAction();
    renderInfo();
  }

  async function refresh() {
    const seq = ++refreshSeq;
    const res = await invoke('state');
    if (seq !== refreshSeq) return false;
    if (!res) return false;
    if (res.error) {
      showToast(res.error, true);
      return false;
    }
    const data = res.data || {};
    state.loaded = true;
    state.mod_found = !!data.mod_found;
    state.installed = !!data.installed;
    state.language_exists = !!data.language_exists;
    state.other_language = !!data.other_language;
    state.backup_exists = !!data.backup_exists;
    state.status = data.status || '';
    state.tone = data.tone || '';
    state.subtitle = data.subtitle || '';
    state.mod_dir = data.mod_dir || '';
    state.entries = Number(data.entries) || 0;
    state.version = data.version || '';
    render();
    if (!initialScrollSettled) {
      content.scrollTop = 0;
      requestAnimationFrame(() => {
        if (initialScrollSettled) return;
        content.scrollTop = 0;
        setTimeout(() => {
          if (!initialScrollSettled) {
            content.scrollTop = 0;
            initialScrollSettled = true;
          }
        }, 220);
      });
    }
    return true;
  }

  async function runAction(action) {
    if (busy) return;
    busy = true;
    renderAction();
    const res = await invoke(action);
    busy = false;
    if (!res) {
      renderAction();
      return;
    }
    if (res.error) {
      showToast(res.error, true);
      renderAction();
      return;
    }
    if (res.message) showToast(res.message);
    await refresh();
  }

  btnInstall.addEventListener('click', () => runAction('install'));
  btnRestore.addEventListener('click', () => runAction('restore'));
  btnFolder.addEventListener('click', async () => {
    const res = await invoke('open_folder');
    if (res && res.error) showToast(res.error, true);
  });
  btnRefresh.addEventListener('click', async () => {
    const ok = await refresh();
    if (ok) showToast('已刷新');
  });

  function settleInitialScroll() {
    initialScrollSettled = true;
  }
  content.addEventListener('wheel', settleInitialScroll, { passive: true });
  content.addEventListener('pointerdown', settleInitialScroll, { passive: true });

  function handleEvent(event) {
    if (!event || typeof event !== 'object') return;
    if (event.type === 'refresh') refresh();
  }

  window.km.onEvent(handleEvent);
  refresh();
})();
