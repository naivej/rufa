(() => {
  const main = document.getElementById('push-app');
  if (!main) return;
  const token = main.dataset.token;
  const mode = main.dataset.mode;
  const base = '/esi/push/' + encodeURIComponent(token);

  let browserSecret = null;
  let channel = null;
  let tabSecret = null;
  let approvalToken = null;
  let stopToken = null;
  let ackToken = null;
  let selectedIndices = [];
  let pollTimer = null;
  let awaitingHandoff = false;
  let pollGeneration = 0;
  const deadline = document.getElementById('deadline');

  const statusBox = document.getElementById('status-box');
  const statusText = document.getElementById('status-text');
  const dynamicArea = document.getElementById('dynamic-area');

  function el(tag, attrs, text) {
    const node = document.createElement(tag);
    if (attrs) {
      for (const [k, v] of Object.entries(attrs)) {
        if (k === 'class') node.className = v;
        else if (v !== null && v !== undefined) node.setAttribute(k, String(v));
      }
    }
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  }

  function clear(node) {
    while (node.firstChild) node.removeChild(node.firstChild);
  }

  function b64url(bytes) {
    let bin = '';
    for (let i = 0; i < bytes.length; i += 1) bin += String.fromCharCode(bytes[i]);
    return btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  }

  function randomB64() {
    const buf = new Uint8Array(32);
    crypto.getRandomValues(buf);
    return b64url(buf);
  }

  async function sha256Hex(text) {
    const data = new TextEncoder().encode(text);
    const digest = await crypto.subtle.digest('SHA-256', data);
    const bytes = new Uint8Array(digest);
    return Array.from(bytes, b => b.toString(16).padStart(2, '0')).join('');
  }

  function setStatus(message, warn) {
    if (!statusBox || !statusText) return;
    statusBox.hidden = false;
    statusText.textContent = message;
    statusBox.classList.toggle('warning', Boolean(warn));
  }

  function closeChannel() {
    if (channel) {
      channel.close();
      channel = null;
    }
  }

  function stopPolling() {
    ++pollGeneration;
    clearTimeout(pollTimer);
  }

  function postJson(path, payload) {
    return fetch(base + path, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload),
    });
  }

  function formatDeadline(status) {
    if (!status.active_deadline) return 'Waiting for the current request';
    return status.active_deadline + ' deadline: ' + status.remaining_seconds + ' s remaining';
  }

  function unresolvedCheckText(u, characterName) {
    return 'A previous request for "' + u.fit_name + '" (fit #' + u.entry_position +
      ', workspace ' + u.workspace + ' revision ' + u.revision +
      ') had an unknown outcome. Check personal fittings in EVE for ' + characterName +
      ' before creating another fitting. Fitting names can repeat and EVE fitting lists can be cached for 300 seconds; a missing list entry proves nothing.';
  }

  function renderProgress(status, controlsActive) {
    if (deadline) deadline.hidden = true;
    const selectionSection = document.getElementById('selection-section');
    if (selectionSection) selectionSection.hidden = true;
    clear(dynamicArea);

    const card = el('section', { class: 'card' });
    card.appendChild(el('span', { class: 'label' }, status.phase));
    const title = status.phase === 'settled'
      ? ('Review settled' + (status.stop_reason ? ' (' + status.stop_reason + ')' : ''))
      : 'Batch status: ' + status.phase;
    card.appendChild(el('h2', null, title));
    card.appendChild(el('p', { class: 'meta' },
      status.server + ' · ' + status.character.name + ' (ID ' + status.character.id + ') · ' + formatDeadline(status)));

    if (status.stop_detail) {
      const detailBox = el('div', { class: 'card warning' });
      detailBox.appendChild(el('p', null, status.stop_detail));
      card.appendChild(detailBox);
    }

    if (status.current_entry !== undefined && status.current_entry !== null) {
      card.appendChild(el('p', null, 'Request currently in flight for fit #' + status.current_entry + '.'));
    }

    const c = status.counts;
    card.appendChild(el('p', { class: 'meta' },
      'Total: ' + c.total + ' · Selected: ' + c.selected + ' · Excluded: ' + c.excluded +
      ' · Created: ' + c.created + ' · Rejected: ' + c.rejected +
      ' · Rate limited: ' + c.rate_limited + ' · Outcome unknown: ' + c.outcome_unknown +
      ' · Not sent: ' + c.not_sent + ' · Pending: ' + c.pending));

    if (status.needs_in_game_check && status.unresolved_check) {
      const warn = el('div', { class: 'card warning' });
      warn.appendChild(el('span', { class: 'label' }, 'In-game check required'));
      const u = status.unresolved_check;
      warn.appendChild(el('p', null, unresolvedCheckText(u, status.character.name)));
      if (controlsActive && ackToken) {
        const ackBtn = el('button', { type: 'button', class: 'primary' }, 'I checked this fitting in EVE');
        ackBtn.addEventListener('click', () => postAcknowledge(ackBtn, body => {
          renderProgress(body, false);
        }));
        const actions = el('div', { class: 'actions' });
        actions.appendChild(ackBtn);
        warn.appendChild(actions);
      }
      card.appendChild(warn);
    }

    const table = el('table');
    const thead = el('thead');
    const hrow = el('tr');
    for (const h of ['#', 'Source', 'Hull', 'Name', 'Status', 'Result']) {
      hrow.appendChild(el('th', null, h));
    }
    thead.appendChild(hrow);
    table.appendChild(thead);

    const tbody = el('tbody');
    for (const fit of status.fits) {
      const tr = el('tr');
      tr.appendChild(el('td', null, String(fit.position)));
      tr.appendChild(el('td', null, 'ws ' + fit.workspace + ' / rev ' + fit.revision + ' (' + fit.origin + ')'));
      tr.appendChild(el('td', null, fit.ship_name));
      tr.appendChild(el('td', null, fit.final_name));
      tr.appendChild(el('td', null, fit.status));
      let detail = '';
      if (fit.fitting_id !== undefined && fit.fitting_id !== null) {
        detail = 'ID ' + fit.fitting_id;
      } else if (fit.status === 'esi_rate_limited') {
        if (fit.retry_after_seconds !== undefined && fit.retry_after_seconds !== null) {
          detail = 'Wait ' + fit.retry_remaining_seconds + ' s (Retry-After: ' + fit.retry_after_seconds + ' s)';
        } else {
          detail = 'Wait unknown; retry later';
        }
      } else if (fit.issue) {
        detail = fit.issue.code + ': ' + fit.issue.detail;
      }
      tr.appendChild(el('td', null, detail));
      tbody.appendChild(tr);
    }
    table.appendChild(tbody);
    card.appendChild(table);

    if (controlsActive && stopToken && status.phase !== 'settled' && status.phase !== 'stopping') {
      const actions = el('div', { class: 'actions' });
      const stopBtn = el('button', { type: 'button' }, 'Stop after current fit');
      stopBtn.addEventListener('click', () => stopBatch(stopBtn));
      actions.appendChild(stopBtn);
      card.appendChild(actions);
    }

    dynamicArea.appendChild(card);
    // Keep polling during result retention. Retry-After and the result deadline
    // keep counting down after the last POST has finished.
  }

  function renderApproval(data) {
    const selectionSection = document.getElementById('selection-section');
    if (selectionSection) selectionSection.hidden = true;
    clear(dynamicArea);

    tabSecret = data.tab_secret;
    approvalToken = data.approval_token;
    stopToken = data.stop_token;
    ackToken = data.ack_token || null;
    selectedIndices = data.selected_indices.slice();
    deadline.textContent = 'Awaiting approval · ' + data.remaining_seconds + ' s remaining';

    const card = el('section', { class: 'card' });
    card.appendChild(el('span', { class: 'label' }, 'Verified character'));
    card.appendChild(el('h2', null, data.character.name + ' · ID ' + data.character.id));
    card.appendChild(el('p', { class: 'meta' }, data.server + ' · Personal fittings'));

    let createBtn = null;
    if (data.needs_in_game_check && data.unresolved_check && ackToken) {
      const warn = el('div', { id: 'approval-check', class: 'card warning' });
      warn.appendChild(el('span', { class: 'label' }, 'Unresolved fitting outcome'));
      const u = data.unresolved_check;
      warn.appendChild(el('p', null, unresolvedCheckText(u, data.character.name)));
      const ackBtn = el('button', { type: 'button' }, 'I checked this fitting in EVE');
      ackBtn.addEventListener('click', () => postAcknowledge(ackBtn, () => {
        warn.remove();
        if (createBtn) createBtn.disabled = false;
        setStatus('Acknowledgement recorded. Nothing was sent. You may now confirm creation.', false);
      }));
      const ackActions = el('div', { class: 'actions' });
      ackActions.appendChild(ackBtn);
      warn.appendChild(ackActions);
      card.appendChild(warn);
    }

    for (const fit of data.fits) {
      const fitCard = el('div', { class: 'card' });
      fitCard.appendChild(el('span', { class: 'label' }, 'Fit #' + fit.position));
      fitCard.appendChild(el('h3', null, fit.final_name));
      fitCard.appendChild(el('p', { class: 'meta' },
        fit.ship_name + ' (type ' + fit.ship_type_id + ') · ws ' + fit.workspace +
        ' rev ' + fit.revision + ' · ' + fit.origin));
      if (fit.description) {
        fitCard.appendChild(el('p', { class: 'meta' }, 'Description sent to EVE:'));
        fitCard.appendChild(el('div', { class: 'notes' }, fit.description));
      } else {
        fitCard.appendChild(el('p', { class: 'meta' }, 'Description left empty.'));
      }
      const table = el('table');
      const thead = el('thead');
      const hrow = el('tr');
      for (const h of ['Location', 'Item', 'Type ID', 'Qty']) hrow.appendChild(el('th', null, h));
      thead.appendChild(hrow);
      table.appendChild(thead);
      const tbody = el('tbody');
      for (const item of fit.items) {
        const tr = el('tr', item.is_loaded_magazine ? { class: 'loaded-mag' } : null);
        tr.appendChild(el('td', null, item.flag + (item.is_loaded_magazine ? ' (magazine)' : '')));
        tr.appendChild(el('td', null, item.name));
        tr.appendChild(el('td', null, String(item.type_id)));
        tr.appendChild(el('td', null, String(item.quantity)));
        tbody.appendChild(tr);
      }
      table.appendChild(tbody);
      fitCard.appendChild(table);

      if (fit.differences.length || fit.warnings.length) {
        const list = el('ul', { class: 'notes-list' });
        for (const d of fit.differences) list.appendChild(el('li', null, d));
        for (const w of fit.warnings) list.appendChild(el('li', null, w));
        fitCard.appendChild(list);
      }
      if (fit.fitting_diagnostics && fit.fitting_diagnostics.length) {
        const diagBox = el('div', { class: 'card warning' });
        diagBox.appendChild(el('span', { class: 'label' }, 'Fitting diagnostics'));
        const diagList = el('ul', { class: 'notes-list' });
        for (const d of fit.fitting_diagnostics) diagList.appendChild(el('li', null, d));
        diagBox.appendChild(diagList);
        fitCard.appendChild(diagBox);
      }
      card.appendChild(fitCard);
    }

    const actions = el('div', { class: 'actions' });
    const cancelBtn = el('button', { type: 'button' }, 'Cancel');
    cancelBtn.addEventListener('click', () => stopBatch(cancelBtn));

    const label = data.fits.length === 1
      ? 'Create one fitting'
      : 'Create ' + data.fits.length + ' fittings';
    createBtn = el('button', { id: 'create-btn', type: 'button', class: 'primary' }, label);
    if (data.needs_in_game_check) createBtn.disabled = true;
    createBtn.addEventListener('click', async () => {
      createBtn.disabled = true;
      cancelBtn.disabled = true;
      try {
        const res = await postJson('/approve', {
          tab_secret: tabSecret,
          approval_token: approvalToken,
          selected_indices: selectedIndices,
        });
        const body = await res.json();
        if (!res.ok) {
          setStatus(body.detail || 'Approval was rejected.', true);
          return;
        }
        approvalToken = null;
        renderProgress(body, true);
        startPolling();
      } catch {
        setStatus('Approval reply was lost. Check status before taking any action.', true);
        startPolling();
      }
    });

    actions.appendChild(cancelBtn);
    actions.appendChild(createBtn);
    card.appendChild(actions);
    dynamicArea.appendChild(card);
  }

  async function stopBatch(btn) {
    if (!tabSecret || !stopToken) return;
    btn.disabled = true;
    try {
      const res = await postJson('/stop', { tab_secret: tabSecret, stop_token: stopToken });
      const body = await res.json();
      if (!res.ok) {
        setStatus(body.detail || 'Stop request failed.', true);
        return;
      }
      approvalToken = null;
      stopToken = null;
      if (body.phase === 'settled') ackToken = null;
      renderProgress(body, body.phase !== 'settled');
    } catch {
      setStatus('Stop request reply was lost. Check status.', true);
    }
  }

  async function postAcknowledge(btn, onSuccess) {
    if (!tabSecret || !ackToken) return;
    btn.disabled = true;
    try {
      const res = await postJson('/acknowledge', { tab_secret: tabSecret, ack_token: ackToken });
      const body = await res.json();
      if (!res.ok) {
        setStatus(body.detail || 'Could not record acknowledgement. Check review status.', true);
        return;
      }
      ackToken = null;
      onSuccess(body);
    } catch {
      setStatus('Acknowledgement reply was lost. Check review status.', true);
    }
  }

  async function pollOnce(generation) {
    try {
      const res = tabSecret
        ? await postJson('/verified-status', { tab_secret: tabSecret })
        : await fetch(base + '/status');
      const data = await res.json();
      // A public status read may have started before the private handoff.
      if (generation !== pollGeneration) return;
      if (!res.ok) {
        stopPolling();
        closeChannel();
        if (deadline) deadline.hidden = true;
        const section = document.getElementById('selection-section');
        if (section) section.hidden = true;
        clear(dynamicArea);
        setStatus('Review no longer available. Check your fittings in EVE.', true);
        return;
      }
      const status = tabSecret ? data.status : data;
      if (deadline) deadline.textContent = status.phase + ' · ' + formatDeadline(status);
      if (tabSecret) {
        stopToken = data.stop_token || null;
        ackToken = data.ack_token || null;
        if (status.phase === 'awaiting_approval' && data.controls_active) {
          // An earlier verified tab may have acknowledged the same outcome.
          const check = document.getElementById('approval-check');
          if (check && !status.needs_in_game_check) {
            check.remove();
            document.getElementById('create-btn').disabled = false;
          }
          return;
        }
      } else if (mode === 'select' && status.phase === 'pending_selection') {
        if (awaitingHandoff) {
          // A blocked _blank form leaves the server's selection untouched.
          closeChannel();
          browserSecret = null;
          awaitingHandoff = false;
          for (const cb of checkboxes) cb.disabled = false;
          cancelBtn.disabled = false;
          updateSelection();
          setStatus('Sign-in did not start. Allow pop-ups for this page and try again.', true);
        }
        return;
      } else if (awaitingHandoff && ['authorizing', 'awaiting_approval'].includes(status.phase)) {
        return;
      }
      if (status.phase === 'settled') {
        closeChannel();
        browserSecret = null;
        awaitingHandoff = false;
        if (statusBox) statusBox.hidden = true;
      }
      renderProgress(status, Boolean(tabSecret && data.controls_active));
    } catch {
      if (generation === pollGeneration) setStatus('Could not reach Rufa for status.', true);
    } finally {
      if (generation === pollGeneration) pollTimer = setTimeout(pollOnce, 1500, generation);
    }
  }

  function startPolling(delay = 0) {
    stopPolling();
    pollTimer = setTimeout(pollOnce, delay, pollGeneration);
  }

  if (mode === 'progress') {
    startPolling();
    return;
  }

  const checkboxes = Array.from(document.querySelectorAll('input[name="fit-select"]'));
  const selectAllBtn = document.getElementById('select-all');
  const deselectAllBtn = document.getElementById('deselect-all');
  const countLabel = document.getElementById('selected-count');
  const authorizeBtn = document.getElementById('authorize-btn');
  const cancelBtn = document.getElementById('cancel-btn');

  function updateSelection() {
    const selected = checkboxes.filter(cb => cb.checked).length;
    if (countLabel) countLabel.textContent = selected + ' of ' + checkboxes.length + ' selected';
    if (selectAllBtn) selectAllBtn.disabled = selected === checkboxes.length;
    if (deselectAllBtn) deselectAllBtn.disabled = selected === 0;
    if (authorizeBtn) authorizeBtn.disabled = selected === 0;
  }

  function lockSelection() {
    for (const cb of checkboxes) cb.disabled = true;
    for (const b of [selectAllBtn, deselectAllBtn, authorizeBtn, cancelBtn]) {
      if (b) b.disabled = true;
    }
  }

  for (const cb of checkboxes) cb.addEventListener('change', updateSelection);
  if (selectAllBtn) {
    selectAllBtn.addEventListener('click', () => {
      for (const cb of checkboxes) cb.checked = true;
      updateSelection();
    });
  }
  if (deselectAllBtn) {
    deselectAllBtn.addEventListener('click', () => {
      for (const cb of checkboxes) cb.checked = false;
      updateSelection();
    });
  }
  updateSelection();
  startPolling(1500);

  if (cancelBtn) {
    cancelBtn.addEventListener('click', async () => {
      lockSelection();
      const formToken = main.dataset.cancelToken;
      const body = new URLSearchParams({ form_token: formToken });
      try {
        const res = await fetch(base + '/cancel', { method: 'POST', body });
        if (res.ok) {
          setStatus('Review cancelled before authorization. Nothing was sent.', false);
          startPolling();
        } else {
          setStatus('Could not cancel review. Check status.', true);
        }
      } catch {
        setStatus('Could not reach Rufa to cancel.', true);
      }
    });
  }

  if (authorizeBtn) {
    authorizeBtn.addEventListener('click', async () => {
      const indices = checkboxes
        .filter(cb => cb.checked)
        .map(cb => Number(cb.value));
      if (!indices.length) return;
      if (typeof BroadcastChannel !== 'function' || !crypto.subtle) {
        setStatus('This browser lacks BroadcastChannel or Web Crypto support required for secure handoff. Cancel this review and use offline EFT export.', true);
        return;
      }
      lockSelection();
      stopPolling();
      let channelName, secretDigest;
      try {
        browserSecret = randomB64();
        channelName = randomB64();
        secretDigest = await sha256Hex(browserSecret);
        channel = new BroadcastChannel(channelName);
      } catch {
        browserSecret = null;
        setStatus('This browser could not start a secure handoff. Cancel this review or let it expire.', true);
        cancelBtn.disabled = false;
        startPolling();
        return;
      }
      awaitingHandoff = true;
      channel.addEventListener('message', async event => {
        const data = event.data;
        if (!data || typeof data.receipt !== 'string' || data.receipt.length !== 43) return;
        stopPolling();
        closeChannel();
        awaitingHandoff = false;
        const secret = browserSecret;
        browserSecret = null;
        try {
          const res = await postJson('/handoff', {
            browser_secret: secret,
            receipt: data.receipt,
          });
          const payload = await res.json();
          if (!res.ok) {
            setStatus(payload.detail || 'Could not complete sign-in handoff.', true);
            startPolling();
            return;
          }
          setStatus('EVE sign-in verified. Review the fittings below before confirming.', false);
          renderApproval(payload);
          startPolling();
        } catch {
          setStatus('Handoff reply was lost. Check status before starting a new review.', true);
          startPolling();
        }
      });

      const form = document.createElement('form');
      form.method = 'POST';
      form.target = '_blank';
      form.setAttribute('rel', 'noopener');
      form.action = base + '/authorize';

      const appendField = (name, value) => {
        const input = document.createElement('input');
        input.type = 'hidden';
        input.name = name;
        input.value = String(value);
        form.appendChild(input);
      };
      appendField('form_token', main.dataset.authToken);
      appendField('secret_digest', secretDigest);
      appendField('channel', channelName);
      for (const idx of indices) appendField('selected', idx);

      document.body.appendChild(form);
      form.submit();
      form.remove();

      setStatus('Complete EVE sign-in in the separate tab. Keep this tab open to review and confirm.', false);
      startPolling(1500);
    });
  }
})();
