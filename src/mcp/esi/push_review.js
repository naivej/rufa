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
  let approvalFailed = false;
  let stopToken = null;
  let ackToken = null;
  let selectedIndices = [];
  let pollTimer = null;
  let awaitingHandoff = false;
  let pollGeneration = 0;
  let lastSettled = false;

  const deadline = document.getElementById('deadline');
  const statusBox = document.getElementById('status-box');
  const statusText = document.getElementById('status-text');
  const dynamicArea = document.getElementById('dynamic-area');

  const PHASE_LABELS = {
    pending_selection: 'Ready to select',
    authorizing: 'Authorizing with EVE',
    awaiting_approval: 'Awaiting approval',
    approved: 'Starting send',
    sending: 'Sending to EVE',
    stopping: 'Stopping after current fit',
    settled: 'Settled',
  };

  const STOP_LABELS = {
    completed: 'Completed',
    cancelled: 'Cancelled',
    denied: 'Sign-in denied',
    character_mismatch: 'Wrong character',
    scope_refused: 'Permission missing',
    scope_mismatch: 'Unexpected permissions',
    authorization_failed: 'Sign-in failed',
    review_expired: 'Review expired',
    sign_in_expired: 'Sign-in expired',
    push_expired: 'Push time limit reached',
    token_expired: 'Write token expired',
    connection_closed: 'Connection closed',
    workspace_released: 'Workspace released',
    rejected: 'Rejected by EVE',
    rate_limited: 'Rate limited by EVE',
    outcome_unknown: 'Outcome unknown — check EVE',
    dispatch_unavailable: 'Dispatch unavailable',
  };

  const ENTRY_LABELS = {
    pending: 'Pending',
    excluded: 'Skipped',
    sending: 'Sending…',
    created: 'Created',
    rejected: 'Rejected',
    esi_rate_limited: 'Rate limited',
    outcome_unknown: 'Check EVE',
    not_sent: 'Not sent',
  };

  const DEADLINE_LABELS = {
    review: 'Review',
    sign_in: 'Sign-in',
    push: 'Push',
    token: 'Token',
    results: 'Results',
  };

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
    pollTimer = null;
  }

  function postJson(path, payload) {
    return fetch(base + path, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload),
    });
  }

  function phaseLabel(phase) {
    return PHASE_LABELS[phase] || phase;
  }

  function stopLabel(reason) {
    return STOP_LABELS[reason] || reason;
  }

  function entryLabel(status) {
    return ENTRY_LABELS[status] || status;
  }

  function entryPillClass(status) {
    if (status === 'created') return 'pill ok';
    if (status === 'sending') return 'pill sending';
    if (status === 'rejected' || status === 'esi_rate_limited' || status === 'outcome_unknown') {
      return 'pill warn';
    }
    return 'pill';
  }

  function formatDeadline(status) {
    if (!status.active_deadline) return 'Waiting for current request';
    const label = DEADLINE_LABELS[status.active_deadline] || status.active_deadline;
    return label + ' · ' + status.remaining_seconds + ' s left';
  }

  function hasActiveRetryCountdown(status) {
    return Array.isArray(status.fits) && status.fits.some(
      fit => fit.status === 'esi_rate_limited' && Number(fit.retry_remaining_seconds) > 0
    );
  }

  function shouldContinuePolling(status) {
    if (status.phase !== 'settled') return true;
    return Boolean(status.needs_in_game_check) || hasActiveRetryCountdown(status);
  }

  function nextPollDelay(status) {
    if (status.phase === 'approved' || status.phase === 'sending' || status.phase === 'stopping') {
      return 250;
    }
    return 1000;
  }

  function unresolvedCheckText(u, characterName) {
    return 'A previous request for "' + u.fit_name + '" (fit #' + u.entry_position +
      ', workspace ' + u.workspace + ' revision ' + u.revision +
      ') had an unknown outcome. Check personal fittings in EVE for ' + characterName +
      ' before creating another fitting. Fitting names can repeat and EVE fitting lists can be cached for 300 seconds; a missing list entry proves nothing.';
  }

  async function copyEftText(btn, text) {
    btn.disabled = true;
    let copied = false;
    if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
      try {
        await navigator.clipboard.writeText(text);
        copied = true;
      } catch {
        copied = false;
      }
    }
    if (!copied) {
      const area = document.createElement('textarea');
      area.value = text;
      area.setAttribute('readonly', '');
      area.style.position = 'fixed';
      area.style.opacity = '0';
      document.body.appendChild(area);
      area.select();
      try {
        copied = document.execCommand('copy');
      } catch {
        copied = false;
      }
      area.remove();
    }
    btn.textContent = copied ? 'Copied' : 'Copy unavailable';
    setTimeout(() => {
      btn.textContent = 'Copy EFT';
      btn.disabled = false;
    }, 1400);
  }

  function wireCopyButtons(root) {
    for (const btn of root.querySelectorAll('.copy-eft-btn')) {
      btn.addEventListener('click', event => {
        event.preventDefault();
        event.stopPropagation();
        const details = btn.closest('details.fit-tab');
        const pre = details ? details.querySelector('pre.eft') : null;
        if (pre) copyEftText(btn, pre.textContent);
      });
    }
  }

  // The selection page already contains the immutable, escaped EFT for each
  // position. Move those nodes with their copy handlers and expansion state.
  // Public status and reopened links have only compact results.
  const fitTabs = Array.from(document.querySelectorAll('#selection-section details.fit-tab'));

  function appendFits(card, fits, approval = false) {
    const list = el('div', { class: 'fit-list' });
    const expandable = Boolean(tabSecret) && fits.length > 1;
    if (expandable) {
      const bar = el('div', { class: 'toolbar' });
      const group = el('div', { class: 'row' });
      for (const [label, open] of [['Expand all', true], ['Collapse all', false]]) {
        const button = el('button', { type: 'button', class: 'sm' }, label);
        button.addEventListener('click', () => {
          for (const tab of list.querySelectorAll('details')) tab.open = open;
        });
        group.appendChild(button);
      }
      bar.appendChild(group);
      card.appendChild(bar);
    }
    for (const fit of fits) {
      let tab = tabSecret && fitTabs[fit.position - 1];
      if (tab) {
        const checkbox = tab.querySelector('input');
        if (checkbox) checkbox.remove();
        if (approval) tab.open = fits.length === 1;
      } else {
        tab = el('div', { class: 'result-row' });
        tab.appendChild(el('h3', { class: 'fit-name' }, fit.ship_name + ' · ' + fit.final_name));
        tab.appendChild(el('div', { class: 'tab-sub' },
          'Fit #' + fit.position + ' · ws ' + fit.workspace + ' rev ' + fit.revision));
        tab.appendChild(el('div', { class: 'tab-right' }));
      }
      if (fit.status) {
        const right = tab.querySelector('.tab-right');
        let result = right.querySelector('.fit-result');
        if (!result) {
          result = el('div', { class: 'fit-result' });
          right.prepend(result);
        }
        let label = entryLabel(fit.status);
        if (fit.fitting_id != null) label += ' · ID ' + fit.fitting_id;
        result.replaceChildren(el('span', { class: entryPillClass(fit.status) }, label));
        if (fit.status === 'esi_rate_limited') {
          const wait = fit.retry_after_seconds == null
            ? 'Wait time unknown. Try again later.'
            : 'Wait ' + fit.retry_remaining_seconds + ' s (Retry-After: ' + fit.retry_after_seconds + ' s)';
          result.appendChild(el('div', { class: 'meta' }, wait));
        } else if (fit.issue) {
          result.appendChild(el('div', { class: 'meta' }, fit.issue.detail));
        }
      }
      list.appendChild(tab);
    }
    card.appendChild(list);
  }

  function renderProgress(status, controlsActive) {
    if (deadline) deadline.hidden = true;
    if (statusBox && (tabSecret || status.phase === 'settled')) statusBox.hidden = true;
    const selectionSection = document.getElementById('selection-section');
    if (selectionSection) selectionSection.hidden = true;
    clear(dynamicArea);

    const cleanCompleted = status.phase === 'settled' && status.stop_reason === 'completed';
    const card = el('section', { class: cleanCompleted ? 'card ok' : 'card' });
    card.appendChild(el('span', { class: 'label' },
      status.phase === 'settled' && status.stop_reason
        ? stopLabel(status.stop_reason)
        : phaseLabel(status.phase)));

    const title = status.phase === 'settled'
      ? (status.stop_reason === 'completed'
          ? (status.counts.created === 1 ? 'Created in EVE' : 'Created ' + status.counts.created + ' fittings in EVE')
          : 'Review finished · ' + stopLabel(status.stop_reason || 'settled'))
      : phaseLabel(status.phase);
    card.appendChild(el('h2', null, title));

    const metaParts = [status.server, status.character.name + ' (ID ' + status.character.id + ')'];
    if (shouldContinuePolling(status)) {
      metaParts.push(formatDeadline(status));
    }
    card.appendChild(el('p', { class: 'meta' }, metaParts.join(' · ')));

    if (status.stop_detail) {
      const detailBox = el('div', { class: 'card warning' });
      detailBox.appendChild(el('p', null, status.stop_detail));
      card.appendChild(detailBox);
    }

    if (status.current_entry !== undefined && status.current_entry !== null) {
      card.appendChild(el('p', null, 'Sending fit #' + status.current_entry + ' to EVE…'));
    }

    const c = status.counts;
    const summaryParts = ['Selected: ' + c.selected + '/' + c.total, 'Created: ' + c.created];
    if (c.excluded) summaryParts.push('Skipped: ' + c.excluded);
    if (c.pending) summaryParts.push('Pending: ' + c.pending);
    if (c.rejected) summaryParts.push('Rejected: ' + c.rejected);
    if (c.rate_limited) summaryParts.push('Rate limited: ' + c.rate_limited);
    if (c.outcome_unknown) summaryParts.push('Check EVE: ' + c.outcome_unknown);
    if (c.not_sent) summaryParts.push('Not sent: ' + c.not_sent);
    card.appendChild(el('p', { class: 'meta' }, summaryParts.join(' · ')));

    if (status.needs_in_game_check && status.unresolved_check) {
      const warn = el('div', { class: 'card warning' });
      warn.appendChild(el('span', { class: 'label' }, 'In-game check required'));
      const u = status.unresolved_check;
      warn.appendChild(el('p', null, unresolvedCheckText(u, status.character.name)));
      if (controlsActive && ackToken) {
        const ackBtn = el('button', { id: 'result-ack', type: 'button', class: 'primary' }, 'I checked this fitting in EVE');
        ackBtn.addEventListener('click', () => postAcknowledge(ackBtn, body => {
          renderProgress(body, false);
          if (!shouldContinuePolling(body)) stopPolling();
        }));
        const actions = el('div', { class: 'actions' });
        actions.appendChild(ackBtn);
        warn.appendChild(actions);
      }
      card.appendChild(warn);
    }

    appendFits(card, status.fits);

    if (controlsActive && stopToken && status.phase !== 'settled' && status.phase !== 'stopping') {
      const actions = el('div', { class: 'actions' });
      const stopBtn = el('button', { type: 'button' }, 'Stop after current fit');
      stopBtn.addEventListener('click', () => stopBatch(stopBtn));
      actions.appendChild(stopBtn);
      card.appendChild(actions);
    }

    if (status.phase === 'settled' && !shouldContinuePolling(status)) {
      card.appendChild(el('p', { class: 'footnote' }, 'Done. You can close this tab safely.'));
    }

    dynamicArea.appendChild(card);
    lastSettled = status.phase === 'settled';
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
    lastSettled = false;
    if (deadline) {
      deadline.hidden = false;
      deadline.textContent = 'Awaiting approval · ' + data.remaining_seconds + ' s left';
    }

    const card = el('section', { class: 'card' });
    card.appendChild(el('span', { class: 'label' }, 'Verified character'));
    card.appendChild(el('h2', null, data.character.name + ' · ID ' + data.character.id));
    card.appendChild(el('p', { class: 'meta' }, data.server + ' · Personal fittings · Click any fit tab to expand its EFT'));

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

    appendFits(card, data.fits, true);

    const actions = el('div', { class: 'actions' });
    const cancelBtn = el('button', { id: 'approval-cancel', type: 'button' }, 'Cancel');
    cancelBtn.addEventListener('click', () => stopBatch(cancelBtn));

    const label = data.fits.length === 1
      ? 'Create one fitting'
      : 'Create ' + data.fits.length + ' fittings';
    createBtn = el('button', { id: 'create-btn', type: 'button', class: 'primary' }, label);
    if (data.needs_in_game_check) createBtn.disabled = true;
    createBtn.addEventListener('click', async () => {
      createBtn.disabled = true;
      cancelBtn.disabled = true;
      // Keep Stop and results reachable even if the approval reply stalls.
      startPolling(250);
      try {
        const res = await postJson('/approve', {
          tab_secret: tabSecret,
          approval_token: approvalToken,
          selected_indices: selectedIndices,
        });
        const body = await res.json();
        if (!createBtn.isConnected) return; // A verified poll already advanced the review.
        if (!res.ok) {
          setStatus(body.detail || 'Approval was rejected.', true);
          approvalFailed = true;
          startPolling();
          return;
        }
        approvalToken = null;
        renderProgress(body, true);
        if (shouldContinuePolling(body)) {
          startPolling(nextPollDelay(body));
        } else {
          stopPolling();
        }
      } catch {
        if (!createBtn.isConnected) return;
        approvalFailed = true;
        setStatus('Approval reply was lost. Check status before taking any action.', true);
        startPolling(250);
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
      if (shouldContinuePolling(body)) {
        startPolling(nextPollDelay(body));
      } else {
        stopPolling();
      }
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
    let nextDelay = 1000;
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
        if (lastSettled) {
          const ack = document.getElementById('result-ack');
          if (ack) {
            ackToken = null;
            ack.remove();
          }
          if (!dynamicArea.querySelector('.retention-ended')) {
            dynamicArea.appendChild(el('p', { class: 'footnote retention-ended' },
              'Result retention ended in Rufa.' + (ack
                ? ' After checking in EVE, acknowledge the outcome in the next verified review.'
                : '')));
          }
          return;
        }
        const section = document.getElementById('selection-section');
        if (section) section.hidden = true;
        clear(dynamicArea);
        setStatus('Review no longer available. Check your fittings in EVE.', true);
        return;
      }
      const status = tabSecret ? data.status : data;
      nextDelay = nextPollDelay(status);
      if (deadline && !deadline.hidden) {
        deadline.textContent = phaseLabel(status.phase) + ' · ' + formatDeadline(status);
      }
      if (tabSecret) {
        stopToken = data.stop_token || null;
        ackToken = data.ack_token || null;
        if (status.phase === 'awaiting_approval' && data.controls_active) {
          // Only a fresh verified read after a failed reply can allow another click.
          if (approvalFailed) {
            approvalFailed = false;
            document.getElementById('approval-cancel').disabled = false;
            document.getElementById('create-btn').disabled = status.needs_in_game_check;
            setStatus('Still awaiting approval. Nothing was sent. You may confirm or cancel.', false);
          }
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
      }
      renderProgress(status, Boolean(tabSecret && data.controls_active));
      if (!shouldContinuePolling(status)) {
        stopPolling();
        return;
      }
    } catch {
      if (generation === pollGeneration && !lastSettled) {
        setStatus('Could not reach Rufa for status.', true);
      }
    } finally {
      if (generation === pollGeneration) {
        pollTimer = setTimeout(pollOnce, nextDelay, generation);
      }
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

  const selectionSection = document.getElementById('selection-section');
  if (selectionSection) wireCopyButtons(selectionSection);

  const checkboxes = Array.from(document.querySelectorAll('input[name="fit-select"]'));
  const selectAllBtn = document.getElementById('select-all');
  const deselectAllBtn = document.getElementById('deselect-all');
  const expandAllBtn = document.getElementById('expand-all');
  const collapseAllBtn = document.getElementById('collapse-all');
  const countLabel = document.getElementById('selected-count');
  const authorizeBtn = document.getElementById('authorize-btn');
  const cancelBtn = document.getElementById('cancel-btn');

  for (const cb of checkboxes) {
    cb.addEventListener('click', event => event.stopPropagation());
    cb.addEventListener('change', updateSelection);
  }

  function updateSelection() {
    const selected = fitTabs.length === 1 ? 1 : checkboxes.filter(cb => cb.checked).length;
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
  if (expandAllBtn && selectionSection) {
    expandAllBtn.addEventListener('click', () => {
      for (const d of selectionSection.querySelectorAll('details.fit-tab')) d.open = true;
    });
  }
  if (collapseAllBtn && selectionSection) {
    collapseAllBtn.addEventListener('click', () => {
      for (const d of selectionSection.querySelectorAll('details.fit-tab')) d.open = false;
    });
  }
  updateSelection();
  startPolling(1000);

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
      const indices = fitTabs.length === 1 ? [0] : checkboxes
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
          startPolling(1000);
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
      startPolling(1000);
    });
  }
})();
