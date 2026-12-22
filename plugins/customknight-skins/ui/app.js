(() => {
  const ICON_PATHS = {
    grid: '<rect x="2.8" y="2.8" width="4.2" height="4.2" rx="1"/><rect x="9" y="2.8" width="4.2" height="4.2" rx="1"/><rect x="2.8" y="9" width="4.2" height="4.2" rx="1"/><rect x="9" y="9" width="4.2" height="4.2" rx="1"/>',
    upload: '<path d="M8 9.2V2.8"/><path d="m5.4 5.4 2.6-2.6 2.6 2.6"/><path d="M3 11.4v1.2a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1v-1.2"/>',
    download: '<path d="M8 2.8v6.4"/><path d="m5.4 6.8 2.6 2.6 2.6-2.6"/><path d="M3 11.4v1.2a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1v-1.2"/>',
    edit: '<path d="M3 13l.6-2.7 6.8-6.8a1.5 1.5 0 0 1 2.1 2.1l-6.8 6.8z"/><path d="M9.4 4.6 11.4 6.6"/>',
    refresh: '<path d="M13.4 8a5.4 5.4 0 1 1-1.58-3.82"/><path d="M13.4 2.6v3.2h-3.2"/>',
    folderOpen: '<path d="M4.4 9.3 5.4 7.4A1.3 1.3 0 0 1 6.6 6.7h6.7a1.3 1.3 0 0 1 1.27 1.67l-1.03 4a1.3 1.3 0 0 1-1.27.93H2.7a1.3 1.3 0 0 1-1.3-1.3V3.3a1.3 1.3 0 0 1 1.3-1.3h2.6a1.3 1.3 0 0 1 1.1.6l.5.8a1.3 1.3 0 0 0 1.1.6h2.9a1.3 1.3 0 0 1 1.3 1.3v1.3"/>',
    trash: '<path d="M2.7 4.3h10.6"/><path d="M6 4.3V3.1a.8.8 0 0 1 .8-.8h2.4a.8.8 0 0 1 .8.8v1.2"/><path d="M4.1 4.3l.55 8.2a1.1 1.1 0 0 0 1.1 1h4.5a1.1 1.1 0 0 0 1.1-1l.55-8.2"/><path d="M6.6 6.8v4"/><path d="M9.4 6.8v4"/>',
    check: '<path d="m3.4 8.4 3 3 6.2-6.6"/>',
    close: '<path d="M4 4l8 8"/><path d="M12 4l-8 8"/>',
    yuque: '<path d="M17.28 2.955c2.97.203 3.756 2.342 3.84 2.597l1.297.096c.13 0 .169.18.054.236-1.323.716-1.727 2.17-1.49 3.118.09.358.254.69.412 1.02.307.642.651 1.418.707 2.981.117 3.24-2.51 6.175-5.789 6.593 1.17-1.187 1.815-2.444 2.12-3.375.606-1.846.508-3.316.055-4.44a4.46 4.46 0 0 0-1.782-2.141c-1.683-1.02-3.22-1.09-4.444-.762.465-.594.876-1.201 1.2-1.864.584-1.65-.102-2.848-.704-3.519-.192-.246-.061-.655.305-.655 1.41 0 2.813.02 4.22.115M3.32 19.107c1.924-2.202 4.712-5.394 7.162-8.15.559-.63 2.769-2.338 5.748-.533.878.532 2.43 2.165 1.332 5.51-.803 2.446-4.408 7.796-15.76 5.844-.227-.039-.511-.354-.218-.687Z"/>'
  };

  function icon(name, size) {
    if (name === 'yuque') {
      return `<svg width="${size}" height="${size}" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">${ICON_PATHS.yuque}</svg>`;
    }
    return `<svg width="${size}" height="${size}" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICON_PATHS[name] || ''}</svg>`;
  }

  const content = document.getElementById('content');
  const grid = document.getElementById('grid');
  const empty = document.getElementById('empty');
  const heroIcon = document.getElementById('hero-icon');
  const heroSubtitle = document.getElementById('hero-subtitle');
  const heroTrailing = document.getElementById('hero-trailing');
  const actionIcon = document.getElementById('action-icon');
  const btnIndex = document.getElementById('btn-index');
  const btnPick = document.getElementById('btn-pick');
  const btnRefresh = document.getElementById('btn-refresh');
  const btnSelect = document.getElementById('btn-select');
  const batchBar = document.getElementById('batch-bar');
  const batchCount = document.getElementById('batch-count');
  const btnSelectAll = document.getElementById('btn-select-all');
  const btnRemoveSelected = document.getElementById('btn-remove-selected');
  const toast = document.getElementById('toast');

  heroIcon.innerHTML = icon('grid', 22);
  actionIcon.innerHTML = icon('upload', 22);
  btnIndex.innerHTML = icon('yuque', 16) + '<span>浏览推荐的公开皮肤</span>';
  btnIndex.addEventListener('click', openSkinIndex);
  btnPick.addEventListener('click', pickArchive);
  btnRefresh.innerHTML = icon('refresh', 14) + '<span>刷新</span>';
  btnRefresh.addEventListener('click', manualRefresh);

  const state = { ready: false, status: '', tone: '', subtitle: '', skins: [] };
  const coverCache = new Map();
  const coverInflight = new Set();
  const coverMissing = new Set();
  let coverObserver = null;
  let loaded = false;
  let initialScrollSettled = false;
  let editing = null;
  let renameDraft = '';
  let currentOp = null;
  let toastTimer = null;
  let pickBusy = false;
  let refreshBusy = false;
  let refreshSeq = 0;
  let refreshScheduled = false;
  let selectMode = false;
  let removeBusy = false;
  const selected = new Set();

  function invoke(action, payload) {
    return window.km.invoke(action, payload || {}).catch((e) => ({ error: String(e) }));
  }

  function renderHero() {
    heroSubtitle.textContent = state.subtitle || '';
    heroTrailing.textContent = '';
    if (!loaded) return;
    if (currentOp) {
      const pct = Math.min(100, Math.max(0, Number(currentOp.pct) || 0));
      const wrap = document.createElement('div');
      wrap.className = 'status-progress';
      const fill = document.createElement('div');
      fill.className = 'status-progress-fill';
      fill.style.width = Math.max(3, pct) + '%';
      const label = document.createElement('div');
      label.className = 'status-progress-label';
      label.textContent = `${currentOp.stage || '安装中…'} ${pct}%`;
      wrap.append(fill, label);
      heroTrailing.appendChild(wrap);
      return;
    }
    if (state.ready) {
      const tone = ['success', 'warning', 'accent'].includes(state.tone) ? state.tone : 'default';
      const badge = document.createElement('span');
      badge.className = `badge tone-${tone}`;
      badge.textContent = state.status || '';
      heroTrailing.appendChild(badge);
      return;
    }
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'status-install';
    button.textContent = '未安装皮肤Mod，点击安装';
    button.addEventListener('click', installMods);
    heroTrailing.appendChild(button);
  }

  function createCover(skin) {
    const cover = document.createElement('div');
    cover.className = 'cover';
    const cached = coverCache.get(skin.name);
    if (skin.has_cover && typeof cached === 'string' && cached) {
      const img = document.createElement('img');
      img.className = 'cover-img';
      img.src = cached;
      img.alt = '';
      img.draggable = false;
      cover.appendChild(img);
    } else {
      const fallback = document.createElement('div');
      fallback.className = 'cover-fallback';
      fallback.innerHTML = icon('grid', 34);
      cover.appendChild(fallback);
      // 只有可显示封面的卡片才进入懒加载观察队列（滚动到哪张取哪张）。
      if (skin.has_cover && !coverMissing.has(skin.name)) {
        cover.dataset.coverName = skin.name;
      }
    }
    const check = document.createElement('button');
    check.type = 'button';
    check.className = 'cover-check';
    check.setAttribute('role', 'checkbox');
    check.setAttribute('aria-label', `选择 ${skin.name}`);
    check.setAttribute('aria-checked', selected.has(skin.name) ? 'true' : 'false');
    check.innerHTML = icon('check', 12);
    check.addEventListener('click', (event) => {
      event.stopPropagation();
      if (selectMode) toggleSelected(skin.name);
    });
    cover.appendChild(check);
    return cover;
  }

  function createNameRow(skin) {
    const nameRow = document.createElement('div');
    nameRow.className = 'name-row';
    if (editing === skin.name) {
      const input = document.createElement('input');
      input.className = 'rename-input';
      input.type = 'text';
      input.value = renameDraft;
      input.maxLength = 80;
      input.spellcheck = false;
      input.addEventListener('input', () => {
        renameDraft = input.value;
      });
      input.addEventListener('keydown', (event) => {
        if (event.key === 'Enter') {
          event.preventDefault();
          commitRename(skin.name);
        } else if (event.key === 'Escape') {
          event.preventDefault();
          cancelRename();
        }
      });
      const confirm = document.createElement('button');
      confirm.type = 'button';
      confirm.className = 'inline-icon edit-confirm';
      confirm.title = '确认';
      confirm.innerHTML = icon('check', 13);
      confirm.addEventListener('mousedown', (event) => event.preventDefault());
      confirm.addEventListener('click', () => commitRename(skin.name));
      const cancel = document.createElement('button');
      cancel.type = 'button';
      cancel.className = 'inline-icon edit-cancel';
      cancel.title = '取消';
      cancel.innerHTML = icon('close', 13);
      cancel.addEventListener('mousedown', (event) => event.preventDefault());
      cancel.addEventListener('click', cancelRename);
      nameRow.append(input, confirm, cancel);
      return nameRow;
    }
    const name = document.createElement('div');
    name.className = 'skin-name';
    name.textContent = skin.name;
    name.title = skin.name;
    const edit = document.createElement('button');
    edit.type = 'button';
    edit.className = 'inline-icon';
    edit.title = '重命名';
    edit.innerHTML = icon('edit', 13);
    edit.addEventListener('click', () => startRename(skin.name));
    nameRow.append(name, edit);
    return nameRow;
  }

  function createCard(skin) {
    const card = document.createElement('div');
    card.className = 'skin-card';
    card.dataset.name = skin.name;
    if (selected.has(skin.name)) card.classList.add('selected');
    card.addEventListener('click', () => {
      if (selectMode) toggleSelected(skin.name);
    });
    card.appendChild(createCover(skin));

    const body = document.createElement('div');
    body.className = 'card-body';
    body.appendChild(createNameRow(skin));
    if (skin.meta) {
      const meta = document.createElement('div');
      meta.className = 'card-meta';
      meta.textContent = skin.meta;
      body.appendChild(meta);
    }

    const actions = document.createElement('div');
    actions.className = 'card-actions';
    const open = document.createElement('button');
    open.type = 'button';
    open.className = 'card-icon-btn card-icon-open';
    open.title = '打开皮肤文件夹';
    open.setAttribute('aria-label', '打开皮肤文件夹');
    open.innerHTML = icon('folderOpen', 16);
    open.addEventListener('click', () => doAction('open_skin_folder', skin.name));
    const remove = document.createElement('button');
    remove.type = 'button';
    remove.className = 'card-icon-btn card-icon-remove';
    remove.title = '移除皮肤';
    remove.setAttribute('aria-label', '移除皮肤');
    remove.innerHTML = icon('trash', 16);
    remove.addEventListener('click', () => doAction('remove', skin.name));
    actions.append(open, remove);
    body.appendChild(actions);
    card.appendChild(body);
    return card;
  }

  function renderGrid(focusRename) {
    const skins = state.skins || [];
    grid.textContent = '';
    grid.classList.toggle('select-mode', selectMode);
    empty.hidden = skins.length > 0;
    const fragment = document.createDocumentFragment();
    for (const skin of skins) fragment.appendChild(createCard(skin));
    grid.appendChild(fragment);
    if (editing) {
      const input = grid.querySelector('.rename-input');
      if (input) {
        input.focus();
        if (focusRename) input.select();
        else input.setSelectionRange(input.value.length, input.value.length);
      }
    }
    observeCovers();
  }

  function applyCover(name, url) {
    if (!url) return;
    for (const card of grid.children) {
      if (card.dataset.name !== name) continue;
      const cover = card.querySelector('.cover');
      if (!cover || cover.querySelector('.cover-img')) break;
      const fallback = cover.querySelector('.cover-fallback');
      if (fallback) fallback.remove();
      const img = document.createElement('img');
      img.className = 'cover-img';
      img.src = url;
      img.alt = '';
      img.draggable = false;
      cover.insertBefore(img, cover.firstChild);
      break;
    }
  }

  // 封面懒加载：只给滚动到可视区域的卡片发 cover 请求；
  // 封面统一由 DLL 从 Knight.png 裁切（同步生成并写盘缓存，结果直接返回）。
  function ensureCoverObserver() {
    if (coverObserver || typeof IntersectionObserver === 'undefined') return;
    coverObserver = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        const target = entry.target;
        coverObserver.unobserve(target);
        const name = target.dataset.coverName;
        if (name) requestCover(name);
      }
    }, { root: content, rootMargin: '120px 0px' });
  }

  function observeCovers() {
    if (typeof IntersectionObserver === 'undefined') {
      for (const skin of state.skins || []) {
        if (skin.has_cover) requestCover(skin.name);
      }
      return;
    }
    ensureCoverObserver();
    if (coverObserver) coverObserver.disconnect();
    for (const cover of grid.querySelectorAll('.cover[data-cover-name]')) {
      coverObserver.observe(cover);
    }
  }

  function requestCover(name) {
    if (!name || coverCache.has(name) || coverInflight.has(name) || coverMissing.has(name)) return;
    coverInflight.add(name);
    invoke('cover', { arg: name }).then((res) => {
      coverInflight.delete(name);
      if (!res || res.error) {
        coverMissing.add(name);
        return;
      }
      const url = typeof res.data === 'string' ? res.data : '';
      if (url) {
        coverCache.set(name, url);
        applyCover(name, url);
        return;
      }
      coverMissing.add(name);
    });
  }

  function render() {
    renderHero();
    renderGrid(false);
    updateBatchBar();
  }

  function toggleSelected(name) {
    if (selected.has(name)) selected.delete(name);
    else selected.add(name);
    syncCardSelection(name);
    updateBatchBar();
  }

  function syncCardSelection(name) {
    const on = selected.has(name);
    for (const card of grid.children) {
      if (card.dataset.name !== name) continue;
      card.classList.toggle('selected', on);
      const check = card.querySelector('.cover-check');
      if (check) check.setAttribute('aria-checked', on ? 'true' : 'false');
    }
  }

  function syncAllCards() {
    for (const skin of state.skins || []) syncCardSelection(skin.name);
  }

  function updateBatchBar() {
    const total = (state.skins || []).length;
    const count = selected.size;
    batchCount.textContent = `已选 ${count} 项`;
    const allSelected = total > 0 && count === total;
    btnSelectAll.textContent = allSelected ? '取消全选' : '全选';
    btnSelectAll.disabled = total === 0;
    btnRemoveSelected.textContent = count > 0 ? `移除选中 (${count})` : '移除选中';
    btnRemoveSelected.disabled = count === 0 || removeBusy;
    btnSelect.disabled = removeBusy;
  }

  function setSelectMode(on) {
    if (selectMode === on) return;
    selectMode = on;
    if (!on) selected.clear();
    editing = null;
    btnSelect.textContent = on ? '退出多选' : '多选';
    btnSelect.classList.toggle('active', on);
    batchBar.hidden = !on;
    renderGrid(false);
    updateBatchBar();
  }

  function toggleSelectAll() {
    const skins = state.skins || [];
    const allSelected = skins.length > 0 && skins.every((skin) => selected.has(skin.name));
    if (allSelected) {
      selected.clear();
    } else {
      for (const skin of skins) selected.add(skin.name);
    }
    syncAllCards();
    updateBatchBar();
  }

  async function removeSelected() {
    if (removeBusy || selected.size === 0) return;
    const names = (state.skins || [])
      .map((skin) => skin.name)
      .filter((name) => selected.has(name));
    if (!names.length) return;
    removeBusy = true;
    updateBatchBar();
    const res = await invoke('remove_skins', { names });
    removeBusy = false;
    if (!res) {
      updateBatchBar();
      return;
    }
    if (res.error && !res.message) {
      showToast(res.error, true);
      updateBatchBar();
      return;
    }
    if (res.message) {
      showToast(res.error ? `${res.message}，${res.error}` : res.message, !!res.error);
    }
    selected.clear();
    setSelectMode(false);
    if (res.refresh) scheduleRefresh();
  }

  btnSelect.addEventListener('click', () => {
    if (removeBusy) return;
    setSelectMode(!selectMode);
  });
  btnSelectAll.addEventListener('click', toggleSelectAll);
  btnRemoveSelected.addEventListener('click', removeSelected);
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && selectMode && !editing) {
      setSelectMode(false);
    }
  });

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
    }, 3000);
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
    loaded = true;
    const data = res.data || {};
    state.ready = !!data.ready;
    state.status = data.status || '';
    state.tone = data.tone || '';
    state.subtitle = data.subtitle || '';
    state.skins = Array.isArray(data.skins) ? data.skins : [];
    if (editing && !state.skins.some((skin) => skin.name === editing)) editing = null;
    for (const name of Array.from(selected)) {
      if (!state.skins.some((skin) => skin.name === name)) selected.delete(name);
    }
    render();
    if (!initialScrollSettled) {
      // WebView 打开时页面可能被焦点/初始尺寸带着滚下去一点，把顶部 padding 裁掉；
      // 首次加载后强制回到顶部，让返回按钮与内容之间留出完整间距。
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

  async function manualRefresh() {
    if (refreshBusy) return;
    refreshBusy = true;
    btnRefresh.disabled = true;
    coverCache.clear();
    coverInflight.clear();
    coverMissing.clear();
    const ok = await refresh();
    refreshBusy = false;
    btnRefresh.disabled = false;
    if (ok) showToast('已刷新');
  }

  function settleInitialScroll() {
    initialScrollSettled = true;
  }
  content.addEventListener('wheel', settleInitialScroll, { passive: true });
  content.addEventListener('pointerdown', settleInitialScroll, { passive: true });
  content.addEventListener('keydown', settleInitialScroll);

  function scheduleRefresh() {
    if (refreshScheduled) return;
    refreshScheduled = true;
    setTimeout(() => {
      refreshScheduled = false;
      refresh();
    }, 0);
  }

  function stopWatchingOp() {
    if (currentOp && currentOp.timer) clearInterval(currentOp.timer);
    currentOp = null;
  }

  function startWatchingOp(opId) {
    stopWatchingOp();
    const op = { id: opId, timer: 0, misses: 0, stage: '准备中…', pct: 0 };
    currentOp = op;
    renderHero();
    op.timer = setInterval(async () => {
      if (currentOp !== op) return;
      let info = null;
      try {
        info = await window.km.getOp(opId);
      } catch (_) {
        info = null;
      }
      if (currentOp !== op) return;
      if (info && info.active) {
        op.misses = 0;
        op.stage = info.stage || '安装中…';
        op.pct = Number(info.pct) || 0;
        renderHero();
      } else {
        op.misses += 1;
        if (op.misses >= 4) {
          stopWatchingOp();
          scheduleRefresh();
        }
      }
    }, 250);
  }

  async function installMods() {
    if (currentOp) return;
    const res = await invoke('install_mod');
    if (!res) return;
    if (res.error) {
      showToast(res.error, true);
      return;
    }
    const names = Array.isArray(res.install_mods) ? res.install_mods : [];
    if (names.length > 0 && res.op_id) {
      startWatchingOp(res.op_id);
      return;
    }
    if (res.message) showToast(res.message);
    scheduleRefresh();
  }

  function startRename(name) {
    editing = name;
    renameDraft = name;
    renderGrid(true);
  }

  function cancelRename() {
    if (editing === null) return;
    editing = null;
    renderGrid(false);
  }

  async function commitRename(oldName) {
    if (editing !== oldName) return;
    const next = renameDraft.trim();
    editing = null;
    if (!next || next === oldName) {
      renderGrid(false);
      return;
    }
    const res = await invoke('rename_skin', { arg: oldName, value: next });
    if (!res) return;
    if (res.error) {
      showToast(res.error, true);
      renderGrid(false);
      return;
    }
    // 改名只就地更新卡片名称，不重扫目录也不重新排序；等用户点「刷新」后再重新扫描排序。
    const skin = (state.skins || []).find((item) => item.name === oldName);
    if (skin) skin.name = next;
    if (coverCache.has(oldName)) {
      coverCache.set(next, coverCache.get(oldName));
      coverCache.delete(oldName);
    }
    coverInflight.delete(oldName);
    coverMissing.delete(oldName);
    renderGrid(false);
    if (res.message) showToast(res.message);
  }

  async function doAction(action, arg) {
    const res = await invoke(action, { arg });
    if (!res) return;
    if (res.error) {
      showToast(res.error, true);
      return;
    }
    if (res.message) showToast(res.message);
    if (res.refresh) scheduleRefresh();
  }

  async function openSkinIndex() {
    const res = await invoke('open_skin_index');
    if (res && res.error) showToast(res.error, true);
  }

  async function pickArchive() {
    if (pickBusy) return;
    let picked = null;
    try {
      picked = await window.km.pickFile({
        prompt: '选择皮肤压缩包（.zip / .7z / .rar，可多选）',
        multiple: true
      });
    } catch (_) {
      picked = null;
    }
    const paths = Array.isArray(picked)
      ? picked.filter((item) => typeof item === 'string' && item)
      : (picked ? [picked] : []);
    if (!paths.length) return;
    pickBusy = true;
    btnPick.disabled = true;
    const res = await invoke('install_skins', { paths });
    pickBusy = false;
    btnPick.disabled = false;
    if (!res) return;
    if (res.error && !res.message) {
      showToast(res.error, true);
      return;
    }
    if (res.message) {
      showToast(res.error ? `${res.message}，${res.error}` : res.message, !!res.error);
      coverCache.clear();
      coverInflight.clear();
      coverMissing.clear();
    }
    if (res.refresh) scheduleRefresh();
  }

  function handleEvent(event) {
    if (!event || typeof event !== 'object') return;
    if (event.type === 'refresh') {
      scheduleRefresh();
      return;
    }
    if (event.type === 'op_done') {
      stopWatchingOp();
      // 一键安装成功不弹成功提示，只刷新状态到「✓ 已就绪」；失败/取消走 3 秒错误 toast。
      if (!event.ok && event.message) showToast(event.message, true);
      scheduleRefresh();
    }
  }

  window.km.onEvent(handleEvent);
  refresh();
})();
