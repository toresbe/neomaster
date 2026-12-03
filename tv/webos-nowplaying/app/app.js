// N.MUSIC now playing, for an LG webOS TV.
//
// neomaster launches this app over SSAP when N.MUSIC starts on the BeoMaster 5, with launch
// parameters { ma_url, ma_token, queue_id, font_url }. font_url is the BM5 serving its own
// BeoFont.ttf (B&O's, so not shipped in this app); without it the TV's sans-serif is used. The app talks to Music Assistant's websocket API
// directly: it reads the BM5's queue and follows queue_updated / queue_time_updated events.
// The last parameters are kept in localStorage, so launching it by hand also works.
//
// It plays no sound: the TV's audio return (TOSLINK to the room's video master) stays silent.
//
// Remote: OK / PLAY / PAUSE toggle play-pause, >> and << step tracks, BACK closes the app.
// For a desktop browser: index.html?ma_url=http://host:8095&ma_token=...&queue_id=...
'use strict';

(function () {
  var STORE = 'nm.nowplaying.params';
  var params = {};
  var ws = null, msgId = 0, pending = {};
  var queue = null;              // the last PlayerQueue
  var elapsed = 0, elapsedAt = 0; // seconds, and Date.now() when sampled
  var retry = 1000;
  var $ = function (id) { return document.getElementById(id); };

  function status(text) { $('status').textContent = text || ''; }

  // ---- parameters ------------------------------------------------------------------------
  function readParams(extra) {
    var p = {};
    try { p = JSON.parse(localStorage.getItem(STORE) || '{}') || {}; } catch (e) { p = {}; }
    var q = new URLSearchParams(location.search);
    ['ma_url', 'ma_token', 'queue_id', 'player_name', 'font_url'].forEach(function (k) { if (q.get(k)) p[k] = q.get(k); });
    var launch = extra;
    if (!launch) {
      try {
        var sys = window.webOSSystem || window.PalmSystem;
        if (sys && sys.launchParams) launch = JSON.parse(sys.launchParams);
      } catch (e) { launch = null; }
    }
    if (launch) for (var k in launch) if (launch[k] !== undefined && launch[k] !== '') p[k] = launch[k];
    try { localStorage.setItem(STORE, JSON.stringify(p)); } catch (e) { /* private mode */ }
    return p;
  }

  // ---- the BM5's font ------------------------------------------------------------------------
  var fontApplied = null;
  function applyFont(url) {
    if (!url || url === fontApplied) return;
    fontApplied = url;
    var css = '@font-face { font-family: "BeoFont"; src: url("' + url.replace(/"/g, '%22') + '") format("truetype"); font-display: swap; }';
    var el = document.getElementById('beofont') || document.head.appendChild(document.createElement('style'));
    el.id = 'beofont';
    el.textContent = css;
    document.body.classList.add('beofont');
  }

  function httpBase() { return (params.ma_url || '').replace(/\/+$/, '').replace(/\/ws$/, ''); }
  function wsUrl() { return httpBase().replace(/^http/, 'ws') + '/ws'; }

  // ---- Music Assistant -------------------------------------------------------------------
  function send(command, args) {
    var id = 'nm' + (++msgId);
    return new Promise(function (resolve, reject) {
      pending[id] = { resolve: resolve, reject: reject };
      ws.send(JSON.stringify({ message_id: id, command: command, args: args || {} }));
    });
  }

  function connect() {
    if (!params.ma_url) { status('Waiting for neomaster (no Music Assistant address yet)'); return; }
    if (ws) { try { ws.close(); } catch (e) { /* closing anyway */ } }
    status('Connecting to Music Assistant');
    var sock = new WebSocket(wsUrl());
    ws = sock;
    sock.onopen = function () {
      var auth = params.ma_token ? send('auth', { token: params.ma_token }) : Promise.resolve();
      auth.then(findQueue).then(function (q) {
        retry = 1000;
        status('');
        update(q);
      }).catch(function (e) { status(String(e)); sock.close(); });
    };
    sock.onmessage = function (ev) {
      var m;
      try { m = JSON.parse(ev.data); } catch (e) { return; }
      if (m.message_id && pending[m.message_id]) {
        var p = pending[m.message_id];
        if (m.partial) return; // list results only; a queue is never partial
        delete pending[m.message_id];
        if (m.error_code || m.error) p.reject(m.details || m.error || ('error ' + m.error_code));
        else p.resolve(m.result);
        return;
      }
      if (!m.event || !queue || m.object_id !== queue.queue_id) return;
      if (m.event === 'queue_updated') update(m.data);
      else if (m.event === 'queue_time_updated' && typeof m.data === 'number') { elapsed = m.data; elapsedAt = Date.now(); }
    };
    sock.onclose = function () {
      if (ws !== sock) return;
      ws = null;
      pending = {};
      status('Music Assistant connection lost; retrying');
      setTimeout(connect, retry);
      retry = Math.min(retry * 2, 30000);
    };
  }

  function findQueue() {
    if (params.queue_id) return send('player_queues/get', { queue_id: params.queue_id });
    var name = params.player_name || 'BeoMaster 5';
    return send('players/all', {}).then(function (players) {
      var p = (players || []).filter(function (x) { return x.display_name === name || x.name === name; })[0];
      if (!p) throw new Error('No Music Assistant player called ' + name);
      params.queue_id = p.active_source || p.player_id;
      return send('player_queues/get', { queue_id: params.queue_id });
    });
  }

  function transport(cmd) {
    if (!ws || !queue) return;
    send('player_queues/' + cmd, { queue_id: queue.queue_id }).catch(function (e) { status(String(e)); });
  }

  // ---- display -----------------------------------------------------------------------------
  function pickCover(images) {
    images = images || [];
    for (var i = 0; i < images.length; i++) if (images[i].type === 'thumb' && images[i].proxy_id) return images[i].proxy_id;
    for (i = 0; i < images.length; i++) if (images[i].proxy_id) return images[i].proxy_id;
    return null;
  }

  function coverId(item) {
    if (!item) return null;
    if (item.image && item.image.proxy_id) return item.image.proxy_id;
    var mi = item.media_item || {};
    return pickCover(mi.metadata && mi.metadata.images) ||
      (mi.album && mi.album.image && mi.album.image.proxy_id) ||
      (mi.image && mi.image.proxy_id) || null;
  }

  var shownCover = null;
  function setCover(id) {
    if (id === shownCover) return;
    shownCover = id;
    var img = $('cover'), back = $('backdrop');
    img.classList.remove('on');
    back.classList.remove('on');
    if (!id) return;
    var url = httpBase() + '/imageproxy/' + encodeURIComponent(id) + '?size=1024&fmt=jpeg';
    var pre = new Image();
    pre.onload = function () {
      if (shownCover !== id) return;
      img.src = url;
      img.classList.add('on');
      back.style.backgroundImage = 'url("' + url + '")';
      back.classList.add('on');
    };
    pre.src = url;
  }

  function fmt(s) {
    if (s === null || s === undefined || !isFinite(s)) return '';
    s = Math.max(0, Math.floor(s));
    var h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60, sec = s % 60;
    var mm = h ? (m < 10 ? '0' : '') + m : String(m);
    return (h ? h + ':' : '') + mm + ':' + (sec < 10 ? '0' : '') + sec;
  }

  function update(q) {
    queue = q;
    if (q.elapsed_time !== null && q.elapsed_time !== undefined) {
      elapsed = q.elapsed_time;
      // elapsed_time_last_updated is the server's Unix time; trust our clock only for the delta
      elapsedAt = q.elapsed_time_last_updated ? Math.min(Date.now(), q.elapsed_time_last_updated * 1000) : Date.now();
    }
    var item = q.current_item;
    var stage = $('stage');
    stage.classList.toggle('empty', !item);
    stage.classList.toggle('paused', q.state === 'paused');
    if (!item) { setCover(null); return; }
    var mi = item.media_item || {};
    var artists = (mi.artists || []).map(function (a) { return a.name; }).join(', ');
    $('title').textContent = mi.name || item.name || '';
    $('artist').textContent = artists;
    $('album').textContent = (mi.album && mi.album.name) || '';
    $('state').textContent = q.state === 'paused' ? 'PAUSED' : '';
    setCover(coverId(item));
    tick();
  }

  function position() {
    if (!queue) return 0;
    var p = elapsed + (queue.state === 'playing' ? (Date.now() - elapsedAt) / 1000 : 0);
    var d = queue.current_item && queue.current_item.duration;
    return d ? Math.min(p, d) : p;
  }

  function tick() {
    var d = queue && queue.current_item && queue.current_item.duration;
    $('progress').classList.toggle('none', !d);
    if (!d) return;
    var p = position();
    $('fill').style.width = (100 * p / d).toFixed(2) + '%';
    $('elapsed').textContent = fmt(p);
    $('duration').textContent = fmt(d);
  }

  // OLED care: drift the layout a little each minute, and fade out after a long pause.
  var drift = 0;
  function care() {
    drift++;
    var dx = Math.round(12 * Math.sin(drift * 0.7)), dy = Math.round(10 * Math.cos(drift * 0.45));
    $('stage').style.transform = 'translate(' + dx + 'px,' + dy + 'px)';
    var idle = !queue || queue.state !== 'playing';
    if (!idle) care.idleSince = 0;
    else if (!care.idleSince) care.idleSince = Date.now();
    $('stage').classList.toggle('asleep', idle && care.idleSince && Date.now() - care.idleSince > 5 * 60 * 1000);
  }

  // ---- input and lifecycle -----------------------------------------------------------------
  document.addEventListener('keydown', function (e) {
    switch (e.keyCode) {
      case 13: case 415: case 19: transport('play_pause'); break; // OK, PLAY, PAUSE
      case 417: case 39: transport('next'); break;               // >>, right
      case 412: case 37: transport('previous'); break;           // <<, left
      case 413: transport('pause'); break;                       // STOP
      case 461: case 27:                                          // BACK
        if (window.webOSSystem && webOSSystem.platformBack) webOSSystem.platformBack(); else window.close();
        break;
      default: return;
    }
    e.preventDefault();
  });

  function relaunch(detail) {
    var before = JSON.stringify([params.ma_url, params.ma_token, params.queue_id]);
    params = readParams(detail || null);
    applyFont(params.font_url);
    if (JSON.stringify([params.ma_url, params.ma_token, params.queue_id]) !== before || !ws) connect();
    var sys = window.webOSSystem || window.PalmSystem;
    if (sys && sys.activate) sys.activate();
  }

  document.addEventListener('webOSLaunch', function (e) { relaunch(e.detail); }, true);
  document.addEventListener('webOSRelaunch', function (e) { relaunch(e.detail); }, true);

  params = readParams(null);
  applyFont(params.font_url);
  connect();
  setInterval(tick, 500);
  setInterval(care, 60 * 1000);
})();
