(() => {
  const main = document.getElementById('handoff-data');
  const note = document.getElementById('handoff-note');
  if (!main) return;
  const channelName = main.dataset.channel;
  const receipt = main.dataset.receipt;
  if (!channelName || !receipt || typeof BroadcastChannel !== 'function') {
    if (note) note.textContent = 'Could not signal the original review tab. Return to your Rufa session, cancel this pending review and start fresh.';
    return;
  }
  const channel = new BroadcastChannel(channelName);
  channel.postMessage({ receipt });
  channel.close();
  if (note) note.textContent = 'Sign-in received. Return to your original Rufa review tab to confirm your fittings. Closing this tab sends nothing.';
})();
