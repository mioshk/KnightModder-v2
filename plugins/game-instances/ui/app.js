(() => {
  const ICON_PATHS = {
    layers: '<path d="M8 2 14 5.3 8 8.6 2 5.3Z"/><path d="M2 8 8 11.3 14 8"/><path d="M2 10.7 8 14 14 10.7"/>',
    play: '<path d="M5.4 3.2v9.6l7.6-4.8z"/>',
    folderOpen: '<path d="M4.4 9.3 5.4 7.4A1.3 1.3 0 0 1 6.6 6.7h6.7a1.3 1.3 0 0 1 1.27 1.67l-1.03 4a1.3 1.3 0 0 1-1.27.93H2.7a1.3 1.3 0 0 1-1.3-1.3V3.3a1.3 1.3 0 0 1 1.3-1.3h2.6a1.3 1.3 0 0 1 1.1.6l.5.8a1.3 1.3 0 0 0 1.1.6h2.9a1.3 1.3 0 0 1 1.3 1.3v1.3"/>',
    trash: '<path d="M2.7 4.3h10.6"/><path d="M6 4.3V3.1a.8.8 0 0 1 .8-.8h2.4a.8.8 0 0 1 .8.8v1.2"/><path d="M4.1 4.3l.55 8.2a1.1 1.1 0 0 0 1.1 1h4.5a1.1 1.1 0 0 0 1.1-1l.55-8.2"/><path d="M6.6 6.8v4"/><path d="M9.4 6.8v4"/>',
    refresh: '<path d="M13.4 8a5.4 5.4 0 1 1-1.58-3.82"/><path d="M13.4 2.6v3.2h-3.2"/>',
    download: '<path d="M8 2.8v6.4"/><path d="m5.4 6.8 2.6 2.6 2.6-2.6"/><path d="M3 11.4v1.2a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1v-1.2"/>',
    console: '<rect x="2" y="2.8" width="12" height="10.4" rx="1.6"/><path d="m4.6 6 2.4 2-2.4 2"/><path d="M8.2 10h3"/>',
    box: '<path d="M2.4 5 8 2.2 13.6 5v6L8 13.8 2.4 11z"/><path d="M2.4 5 8 7.8 13.6 5"/><path d="M8 7.8v6"/>',
    chevron: '<path d="m4 6 4 4 4-4"/>',
    check: '<path d="m3.5 8.2 3 3 6-6.4"/>'
  };

  function icon(name, size) {
    return `<svg width="${size}" height="${size}" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICON_PATHS[name] || ''}</svg>`;
  }

  const $ = (id) => document.getElementById(id);
  const content = $('content');
  const heroIcon = $('hero-icon');
  const heroTrailing = $('hero-trailing');
  const gameTabs = $('game-tabs');
  const createPanel = $('create-panel');
  const versionSelect = $('version-select');
  const versionTrigger = $('version-trigger');
  const versionTriggerIcon = $('version-trigger-icon');
  const versionTriggerLabel = $('version-trigger-label');
  const versionTriggerDesc = $('version-trigger-desc');
  const versionTriggerChevron = $('version-trigger-chevron');
  const versionMenu = $('version-menu');
  const rootInput = $('root-path');
  const createHint = $('create-hint');
  const btnCreate = $('btn-create');
  const taskPanel = $('task-panel');
  const taskSpinner = $('task-spinner');
  const taskTitle = $('task-title');
  const taskSub = $('task-sub');
  const taskProgressFill = $('task-progress-fill');
  const taskCommandWrap = $('task-command-wrap');
  const taskCommand = $('task-command');
  const taskSteps = $('task-steps');
  const taskWaitingActions = $('task-waiting-actions');
  const btnCancel = $('btn-cancel');
  const grid = $('instance-grid');
  const empty = $('empty');
  const listTitle = $('list-title');
  const deleteModal = $('delete-modal');
  const deleteModalBody = $('delete-modal-body');
  const deleteModalPath = $('delete-modal-path');
  const deleteModalIcon = $('delete-modal-icon');
  const btnDeleteCancel = $('btn-delete-cancel');
  const btnDeleteConfirm = $('btn-delete-confirm');
  const toast = $('toast');

  const GAME_NAMES = { hk: '空洞骑士', ss: '丝之歌' };
  const GAME_ICON_SRC = {
    hk: 'icons/hollow-knight.png',
    ss: 'icons/silksong.png'
  };

  function gameIconHtml(game, className) {
    const src = GAME_ICON_SRC[game] || GAME_ICON_SRC.hk;
    return `<img class="${className}" src="${src}" alt="" aria-hidden="true" draggable="false">`;
  }
  const state = {
    game: 'hk',
    data: null,
    selectedVersion: { hk: 'public', ss: 'public' },
    pending: null,
    busy: false,
    refreshSeq: 0,
    pollTimer: 0
  };
  let toastTimer = null;
  let initialScrollSettled = false;

  heroIcon.innerHTML = gameIconHtml(state.game, 'hero-game-icon');
  deleteModalIcon.innerHTML = icon('trash', 14);
  versionTriggerIcon.innerHTML = icon('layers', 15);
  versionTriggerChevron.innerHTML = icon('chevron', 16);
  $('btn-refresh').innerHTML = icon('refresh', 13) + '<span>刷新</span>';
  $('btn-copy-command').innerHTML = icon('download', 13) + '<span>复制命令</span>';
  $('btn-open-console').innerHTML = icon('console', 13) + '<span>打开 Steam 控制台</span>';

  function invoke(action, payload) {
    const body = Object.assign({ game: state.game }, payload || {});
    return window.km.invoke(action, body).catch((e) => ({ error: String(e), data: null }));
  }

  function formatBytes(bytes) {
    const value = Number(bytes) || 0;
    if (value <= 0) return '0 B';
    if (value >= 1024 * 1024 * 1024) return (value / (1024 * 1024 * 1024)).toFixed(2) + ' GB';
    if (value >= 1024 * 1024) return (value / (1024 * 1024)).toFixed(0) + ' MB';
    if (value >= 1024) return (value / 1024).toFixed(0) + ' KB';
    return value + ' B';
  }

  function showToast(message, isError) {
    const text = String(message || '').trim();
    if (!text) return;
    const inner = document.createElement('div');
    inner.className = 'toast-inner';
    inner.textContent = text;
    toast.textContent = '';
    toast.appendChild(inner);
    toast.classList.toggle('error', !!isError);
    toast.hidden = false;
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => {
      toast.hidden = true;
      toastTimer = null;
    }, 3200);
  }

  function joinPath(base, name) {
    const text = String(base || '').replace(/[\\/]+$/, '');
    return text ? `${text}\\${name}` : name;
  }

  function updateCreateState() {
    const steamFound = !!(state.data && state.data.steam_found);
    btnCreate.disabled = state.busy || !steamFound || !!state.pending;
    const label = state.busy ? '正在准备…' : '下载并保存';
    btnCreate.innerHTML = icon('download', 13) + `<span>${label}</span>`;
    if (!state.data) return;
    const versions = (state.data.versions && state.data.versions[state.game]) || [];
    const picked = versions.find((v) => v.key === state.selectedVersion[state.game]) || versions[0];
    const root = (state.data.roots && state.data.roots[state.game]) || '';
    createHint.classList.toggle('warn', !steamFound);
    if (!steamFound) {
      createHint.textContent = '请先安装并登录 Steam';
    } else if (!picked) {
      createHint.textContent = '';
    } else {
      const target = joinPath(root, picked.key);
      createHint.textContent = target;
    }
    createHint.title = createHint.textContent;
  }

  function openVersionMenu() {
    if (versionTrigger.disabled) return;
    versionMenu.hidden = false;
    versionSelect.classList.add('open');
    versionTrigger.setAttribute('aria-expanded', 'true');
  }

  function closeVersionMenu() {
    versionMenu.hidden = true;
    versionSelect.classList.remove('open');
    versionTrigger.setAttribute('aria-expanded', 'false');
  }

  function renderVersions() {
    const versions = (state.data && state.data.versions && state.data.versions[state.game]) || [];
    let selected = state.selectedVersion[state.game];
    if (!versions.some((v) => v.key === selected)) {
      selected = versions.length ? versions[0].key : '';
      state.selectedVersion[state.game] = selected;
    }
    const current = versions.find((v) => v.key === selected) || null;
    versionTrigger.disabled = versions.length === 0;
    versionTriggerLabel.textContent = current ? current.label : '选择版本';
    versionTriggerDesc.textContent = current ? current.description : '';
    versionMenu.textContent = '';

    for (const version of versions) {
      const isSelected = version.key === selected;
      const option = document.createElement('button');
      option.type = 'button';
      option.className = 'select-option' + (isSelected ? ' selected' : '');
      option.setAttribute('role', 'option');
      option.setAttribute('aria-selected', isSelected ? 'true' : 'false');

      const texts = document.createElement('span');
      texts.className = 'select-option-text';
      const label = document.createElement('span');
      label.className = 'select-option-label';
      label.textContent = version.label;
      const desc = document.createElement('span');
      desc.className = 'select-option-desc';
      desc.textContent = version.description;
      texts.append(label, desc);

      const check = document.createElement('span');
      check.className = 'select-option-check';
      if (isSelected) check.innerHTML = icon('check', 14);

      option.append(texts, check);
      option.addEventListener('click', () => {
        state.selectedVersion[state.game] = version.key;
        closeVersionMenu();
        renderVersions();
        updateCreateState();
      });
      versionMenu.appendChild(option);
    }
  }

  function renderInstances() {
    const all = ((state.data && state.data.instances && state.data.instances[state.game]) || [])
      .slice()
      .sort((a, b) => (Number(b.created_at) || 0) - (Number(a.created_at) || 0));
    listTitle.textContent = '我的版本';
    grid.textContent = '';
    empty.hidden = all.length > 0;
    empty.innerHTML = `<span class="empty-icon">${gameIconHtml(state.game, 'empty-game-icon')}</span><span class="empty-text">还没有${GAME_NAMES[state.game]}版本</span>`;

    for (const raw of all) {
      const item = Object.assign({ game: state.game }, raw);
      const card = document.createElement('div');
      card.className = 'instance-card';

      const top = document.createElement('div');
      top.className = 'instance-top';
      const iconBox = document.createElement('div');
      iconBox.className = 'instance-icon';
      iconBox.innerHTML = gameIconHtml(item.game, 'instance-game-icon');
      const body = document.createElement('div');
      body.className = 'instance-body';

      const nameRow = document.createElement('div');
      nameRow.className = 'instance-name-row';
      const name = document.createElement('span');
      name.className = 'instance-name';
      name.textContent = item.name;
      name.title = item.name;
      nameRow.appendChild(name);
      if (item.version_label && item.version_label !== item.name) {
        const badge = document.createElement('span');
        badge.className = 'badge tone-accent';
        badge.textContent = item.version_label;
        nameRow.appendChild(badge);
      }
      const path = document.createElement('div');
      path.className = 'instance-path';
      path.textContent = item.path;
      path.title = item.path;
      body.append(nameRow, path);
      top.append(iconBox, body);

      const meta = document.createElement('div');
      meta.className = 'instance-meta';
      const dot = document.createElement('span');
      dot.className = 'dot' + (item.has_exe ? '' : ' missing');
      const metaText = document.createElement('span');
      const created = item.created_at ? new Date(item.created_at) : null;
      const createdText = created && !isNaN(created.getTime())
        ? created.toLocaleDateString('zh-CN')
        : '';
      metaText.textContent = item.has_exe
        ? (createdText ? `主程序正常 · ${createdText}` : '主程序正常')
        : '未找到主程序';
      meta.append(dot, metaText);

      const actions = document.createElement('div');
      actions.className = 'instance-actions';
      const launch = document.createElement('button');
      launch.type = 'button';
      launch.className = 'btn btn-install';
      launch.disabled = !item.has_exe;
      launch.innerHTML = icon('play', 13) + '<span>启动</span>';
      launch.addEventListener('click', () => launchInstance(item.game, item.name));
      const open = document.createElement('button');
      open.type = 'button';
      open.className = 'btn btn-ghost';
      open.innerHTML = icon('folderOpen', 13) + '<span>打开目录</span>';
      open.addEventListener('click', () => openInstance(item.game, item.name));
      const remove = document.createElement('button');
      remove.type = 'button';
      remove.className = 'btn btn-danger';
      remove.title = '删除版本';
      remove.setAttribute('aria-label', '删除版本');
      remove.innerHTML = icon('trash', 15) + '<span>删除</span>';
      remove.addEventListener('click', () => openDeleteModal(item.game, item.name, item.path));
      actions.append(launch, open, remove);

      card.append(top, meta, actions);
      grid.appendChild(card);
    }
  }

  let deleteTarget = null;

  function openDeleteModal(game, name, path) {
    deleteTarget = { game, name };
    deleteModalBody.textContent = `删除${GAME_NAMES[game] || ''}版本「${name}」？`;
    deleteModalPath.textContent = path || '';
    deleteModalPath.hidden = !path;
    btnDeleteConfirm.disabled = false;
    deleteModal.hidden = false;
  }

  function closeDeleteModal() {
    deleteTarget = null;
    deleteModal.hidden = true;
    btnDeleteConfirm.disabled = false;
  }

  async function confirmDeleteModal() {
    if (!deleteTarget) return;
    const target = deleteTarget;
    btnDeleteConfirm.disabled = true;
    deleteModal.hidden = true;
    deleteTarget = null;
    await deleteInstance(target.game, target.name);
    btnDeleteConfirm.disabled = false;
  }

  function showTask(pending) {
    if (!pending) {
      taskPanel.hidden = true;
      return;
    }
    taskPanel.hidden = false;
    const importing = pending.step === 'importing';
    taskPanel.classList.toggle('importing', importing);
    taskSpinner.classList.toggle('importing', importing);
    taskCommandWrap.hidden = importing;
    taskSteps.hidden = importing;
    taskWaitingActions.hidden = importing;
    btnCancel.disabled = importing;
    taskCommand.textContent = pending.command || '';

    const label = `${GAME_NAMES[pending.game] || ''} · ${pending.instance} · ${pending.version_label || ''}`;
    let pct = 0;
    if (importing) {
      taskTitle.textContent = '正在导入版本';
      const done = Number(pending.bytes_done) || 0;
      const total = Number(pending.bytes_total) || 0;
      pct = total > 0 ? Math.min(100, (done / total) * 100) : 0;
      taskSub.textContent = `${pending.stage || '正在导入…'} · ${label}${total > 0 ? ` · ${formatBytes(done)} / ${formatBytes(total)}` : ''}`;
    } else {
      taskTitle.textContent = '等待 Steam 下载';
      const total = Number(pending.total_bytes) || 0;
      const expected = Number(pending.expected_size) || Number(pending.approx_size) || 0;
      pct = expected > 0 ? Math.min(99, (total / expected) * 100) : 0;
      taskSub.textContent = total > 0
        ? `${label} · Steam 已写入 ${formatBytes(total)}`
        : label;
    }
    taskProgressFill.style.width = Math.max(3, pct) + '%';
  }

  function stopPolling() {
    if (state.pollTimer) {
      clearInterval(state.pollTimer);
      state.pollTimer = 0;
    }
  }

  function startPolling() {
    stopPolling();
    state.pollTimer = setInterval(pollTask, 1500);
    pollTask();
  }

  async function pollTask() {
    if (!state.pending) {
      stopPolling();
      return;
    }
    const res = await invoke('poll_task', {});
    if (!state.pending || !res) return;
    const data = res.data;
    if (!data || !data.active) {
      stopPolling();
      state.pending = null;
      taskPanel.hidden = true;
      if (res.error) showToast(res.error, true);
      else if (res.message) showToast(res.message);
      refresh();
      return;
    }
    state.pending = data;
    showTask(data);
  }

  function applyState(data) {
    state.data = data;
    if (data.game && (data.game === 'hk' || data.game === 'ss')) state.game = data.game;
    document.body.dataset.game = state.game;
    heroIcon.innerHTML = gameIconHtml(state.game, 'hero-game-icon');
    for (const tab of gameTabs.querySelectorAll('.game-tab')) {
      const active = tab.dataset.game === state.game;
      tab.classList.toggle('active', active);
      tab.setAttribute('aria-selected', active ? 'true' : 'false');
    }
    const count = ((data.instances && data.instances[state.game]) || []).length;
    heroTrailing.textContent = '';
    if (!data.steam_found) {
      const warn = document.createElement('span');
      warn.className = 'badge tone-warning';
      warn.textContent = '未检测到 Steam';
      heroTrailing.appendChild(warn);
    } else {
      const badge = document.createElement('span');
      badge.className = 'badge tone-accent';
      badge.textContent = `${count} 个版本`;
      heroTrailing.appendChild(badge);
    }
    if (document.activeElement !== rootInput) {
      rootInput.value = (data.roots && data.roots[state.game]) || '';
    }
    renderVersions();
    renderInstances();
    updateCreateState();
  }

  async function refresh() {
    const seq = ++state.refreshSeq;
    const res = await invoke('state', {});
    if (seq !== state.refreshSeq) return false;
    if (!res) return false;
    if (res.error && !res.data) {
      showToast(res.error, true);
      return false;
    }
    applyState(res.data || {});
    const pending = res.data && res.data.pending;
    if (pending && pending.active) {
      state.pending = pending;
      showTask(pending);
      if (!state.pollTimer) startPolling();
    } else if (!state.pending) {
      taskPanel.hidden = true;
    }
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

  async function createInstance() {
    if (state.busy || state.pending || !state.data) return;
    if (!state.data.steam_found) {
      showToast('未检测到 Steam', true);
      return;
    }
    const version = state.selectedVersion[state.game];
    if (!version) {
      showToast('请选择版本', true);
      return;
    }
    state.busy = true;
    updateCreateState();
    const res = await invoke('prepare_download', { version });
    state.busy = false;
    updateCreateState();
    if (!res) return;
    if (res.error) {
      showToast(res.error, true);
      return;
    }
    const pending = res.data;
    if (pending && pending.active) {
      state.pending = pending;
      showTask(pending);
      startPolling();
      if (pending.existing) {
        showToast('检测到已下载文件，正在导入');
      } else if (!pending.clipboard_ok) {
        showToast('请在 Steam 控制台输入下载命令');
      } else {
        showToast('已复制命令，在 Steam 控制台粘贴并回车');
      }
    } else if (res.message) {
      showToast(res.message);
      refresh();
    }
  }

  async function copyCommand() {
    const res = await invoke('copy_command', {});
    if (!res) return;
    if (res.error) showToast(res.error, true);
    else if (res.message) showToast(res.message);
  }

  async function openConsole() {
    const res = await invoke('open_console', {});
    if (res && res.error) showToast(res.error, true);
  }

  async function cancelTask() {
    const res = await invoke('cancel_task', {});
    if (!res) return;
    if (res.error) {
      showToast(res.error, true);
      return;
    }
    stopPolling();
    state.pending = null;
    taskPanel.hidden = true;
    if (res.message) showToast(res.message);
    refresh();
  }

  async function openRoot() {
    const res = await invoke('open_root', {});
    if (res && res.error) showToast(res.error, true);
  }

  async function applyRoot(path) {
    const res = await invoke('set_root', { path });
    if (!res) return false;
    if (res.error) {
      showToast(res.error, true);
      return false;
    }
    if (res.message) showToast(res.message);
    refresh();
    return true;
  }

  async function saveRoot() {
    await applyRoot(rootInput.value.trim());
  }

  async function pickRoot() {
    if (!window.km || typeof window.km.pickFolder !== 'function') {
      saveRoot();
      return;
    }
    const picked = await window.km.pickFolder({ prompt: '选择版本存放目录' });
    if (!picked || typeof picked !== 'string') return;
    const path = picked.trim().replace(/[\\/]+$/, '');
    if (!path) return;
    rootInput.value = path;
    await applyRoot(path);
  }

  async function launchInstance(game, name) {
    const res = await invoke('launch_instance', { game, name });
    if (!res) return;
    if (res.error) showToast(res.error, true);
    else if (res.message) showToast(res.message);
  }

  async function openInstance(game, name) {
    const res = await invoke('open_instance', { game, name });
    if (res && res.error) showToast(res.error, true);
  }

  async function deleteInstance(game, name) {
    const res = await invoke('delete_instance', { game, name });
    if (!res) return;
    if (res.error) {
      showToast(res.error, true);
      return;
    }
    if (res.message) showToast(res.message);
    if (res.refresh) refresh();
  }

  for (const tab of gameTabs.querySelectorAll('.game-tab')) {
    tab.addEventListener('click', () => {
      const next = tab.dataset.game;
      if (next === state.game) return;
      closeVersionMenu();
      state.game = next;
      refresh();
    });
  }

  versionTrigger.addEventListener('click', () => {
    if (versionMenu.hidden) openVersionMenu();
    else closeVersionMenu();
  });
  document.addEventListener('click', (event) => {
    if (!versionSelect.contains(event.target)) closeVersionMenu();
  });
  rootInput.addEventListener('keydown', (event) => {
    if (event.key === 'Enter') {
      event.preventDefault();
      saveRoot();
    }
  });
  btnCreate.addEventListener('click', createInstance);
  $('btn-copy-command').addEventListener('click', copyCommand);
  $('btn-open-console').addEventListener('click', openConsole);
  btnCancel.addEventListener('click', cancelTask);
  $('btn-refresh').addEventListener('click', () => refresh());
  $('btn-save-root').addEventListener('click', pickRoot);
  $('btn-open-root').addEventListener('click', openRoot);
  btnDeleteCancel.addEventListener('click', closeDeleteModal);
  btnDeleteConfirm.addEventListener('click', confirmDeleteModal);
  deleteModal.addEventListener('click', (event) => {
    if (event.target === deleteModal) closeDeleteModal();
  });
  document.addEventListener('keydown', (event) => {
    if (event.key !== 'Escape') return;
    if (!versionMenu.hidden) closeVersionMenu();
    if (!deleteModal.hidden) closeDeleteModal();
  });

  content.addEventListener('wheel', () => { initialScrollSettled = true; }, { passive: true });
  content.addEventListener('pointerdown', () => { initialScrollSettled = true; }, { passive: true });
  content.addEventListener('keydown', () => { initialScrollSettled = true; });

  window.km.onEvent((event) => {
    if (event && event.type === 'refresh') refresh();
  });

  refresh();
})();
