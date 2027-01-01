// The view of a station (stations.md D1616, D1629): noVNC, unmodified, bundled as an ES
// module into assets/vnc.js (noVNC awaits at the top level, which an IIFE cannot) and
// loaded by main.rs with type="module". The .mjs name keeps it an ES module: package.json
// says commonjs, which made esbuild wrap it in a function where that await is illegal. noVNC is MPL-2.0: its files stay
// as they are in node_modules/@novnc/novnc, this glue only calls them.
//
// window.pnexVnc:
//   connect(hostId, url) → bool    opens the websocket of the view in the host element
//   state(hostId) → 'connecting' | 'connected' | 'closed:<code>' | ''
//   disconnect(hostId)
// No clipboard handler: PNeX keeps no clipboard of the station (requirement 8).
import RFB from '@novnc/novnc';

const hosts = {};

function connect(id, url) {
  const host = document.getElementById(id);
  if (!host) return false;
  disconnect(id);
  const rfb = new RFB(host, url, { shared: false });
  rfb.scaleViewport = true;
  rfb.resizeSession = false;
  rfb.focusOnClick = true;
  const entry = { rfb, state: 'connecting' };
  hosts[id] = entry;
  rfb.addEventListener('connect', () => { entry.state = 'connected'; rfb.focus(); });
  rfb.addEventListener('disconnect', (e) => {
    entry.state = 'closed:' + (e.detail && e.detail.clean ? 'clean' : 'lost');
  });
  return true;
}

function disconnect(id) {
  const entry = hosts[id];
  if (!entry) return;
  delete hosts[id];
  try { entry.rfb.disconnect(); } catch (_) { /* already closed */ }
}

window.pnexVnc = {
  connect,
  state: (id) => (hosts[id] ? hosts[id].state : ''),
  disconnect,
};
