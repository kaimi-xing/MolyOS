/**
 * Moly Studio — IoT & Multi-Board Extension Module
 *
 * Adds:
 * - Multi-Board HAL v1 Capability Auto-Probe (ESP32-C3 / QEMU virt / ARM Cortex-M3 / SiFive U540)
 * - Visual Wi-Fi Scanner + Masked Password Provisioning + Save-to-KV + NTP Sync
 * - Visual BLE 5.0 Radar (RSSI signal bars, sorted strongest-first)
 * - Built-in MQTT 3.1.1 Control Console (Connect / Pub / Sub / Recv / Close)
 * - Cable-Free LAN Wireless OTA Push (`POST /api/ota/push` -> `/ota/<filename>`)
 * - Pure HTML5 Canvas Live JSONL Telemetry Waveform Chart (auto-parses `evt::emit`/`evt::kv`)
 */
(() => {
  const $ = (id) => document.getElementById(id);
  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  const hook = window.MolyStudio;
  if (!hook) return;

  const COLORS = ['#38bdf8', '#34d399', '#fbbf24', '#f472b6', '#a78bfa', '#fb7185'];
  const MAX_POINTS = 90;

  let studioInfo = { lan_ip: '127.0.0.1', studio_port: 8765 };
  let boardInfo = null;
  let wirelessState = { wifi: { supported: true }, mqtt: { supported: true } };

  // Telemetry state
  let telePaused = false;
  let teleLineBuf = '';
  let teleCount = 0;
  let teleSeries = new Map(); // key -> { color, points: [{t, v}] }
  let teleRows = []; // [{ts, topic, key, val}]

  function rssiBarsHtml(rssi) {
    const level = rssi >= -55 ? 4 : rssi >= -67 ? 3 : rssi >= -78 ? 2 : 1;
    const heights = [3, 5, 7, 10];
    return (
      '<span class="rssi-bars">' +
      heights
        .map((h, i) => `<span class="rssi-bar${i < level ? ' on' : ''}" style="height:${h}px"></span>`)
        .join('') +
      '</span>'
    );
  }

  // --- 1. Multi-Board HAL v1 Capability Probe & Dynamic UI Adaptation ---
  function applyBoardCapabilities(info) {
    boardInfo = info;
    const pill = $('boardPill');
    if (!info || !info.board) {
      pill.classList.add('hidden');
      $('wifiPill').classList.add('hidden');
      $('mqttPill').classList.add('hidden');
      document.querySelectorAll('[data-cap]').forEach((el) => el.classList.remove('cap-disabled'));
      return;
    }

    const shortBoard = info.board.split('(')[0].trim();
    pill.textContent = `${shortBoard} · HAL ${info.hal_abi || 'v1.0'}`;
    pill.title = `${info.board} | ${info.arch} | Caps: ${(info.caps || []).join('/') || 'Core-Only'}`;
    pill.classList.remove('hidden');

    const caps = new Set(info.caps || []);
    document.querySelectorAll('[data-cap]').forEach((el) => {
      const req = el.getAttribute('data-cap');
      const supported = caps.has(req);
      el.classList.toggle('cap-disabled', !supported);
    });

    const isEsp32 = info.board.toLowerCase().includes('esp32');
    const cardFlash = $('cardFlash');
    if (cardFlash) {
      cardFlash.style.opacity = isEsp32 ? '1' : '0.55';
    }
  }

  function updateWirelessPills(st) {
    wirelessState = st || wirelessState;
    const wp = $('wifiPill');
    const mp = $('mqttPill');
    const w = wirelessState.wifi || {};
    const m = wirelessState.mqtt || {};

    if (w.supported && w.connected) {
      wp.textContent = `Wi-Fi: ${w.ssid || 'ON'} (${w.ip ? w.ip.split('/')[0] : '...'} · ${w.rssi}dBm)`;
      wp.classList.remove('hidden');
    } else if (w.supported && w.radio_on) {
      wp.textContent = 'Wi-Fi: ON (Idle)';
      wp.classList.remove('hidden');
    } else {
      wp.classList.add('hidden');
    }

    if (m.supported && m.connected) {
      mp.textContent = `MQTT: ${m.broker}:${m.port}`;
      mp.classList.remove('hidden');
    } else {
      mp.classList.add('hidden');
    }

    const meta = $('wifiMetaText');
    if (meta) {
      if (!w.supported) {
        meta.textContent = 'Wi-Fi unsupported on this board (HAL v1)';
      } else if (w.connected) {
        meta.textContent = `CONNECTED '${w.ssid}' | IP ${w.ip || 'none'} | ch ${w.channel} | ${w.rssi} dBm | MAC ${w.mac}`;
      } else {
        meta.textContent = w.radio_on ? `Radio ON | MAC ${w.mac} | Disconnected` : `Radio OFF | MAC ${w.mac || '—'}`;
      }
    }
  }

  async function probeBoardAndWireless() {
    if (!hook.isConnected()) {
      applyBoardCapabilities(null);
      return;
    }
    try {
      const rInfo = await fetch('/api/info');
      if (rInfo.ok) studioInfo = await rInfo.json();
    } catch (_) {}

    try {
      const res = await fetch('/api/board/info');
      if (res.ok) {
        const bi = await res.json();
        applyBoardCapabilities(bi);
        if ((bi.caps || []).includes('Wi-Fi')) {
          const wRes = await fetch('/api/wireless/status');
          if (wRes.ok) updateWirelessPills(await wRes.json());
        } else {
          updateWirelessPills({ wifi: { supported: false }, mqtt: { supported: false } });
        }
      }
    } catch (_) {}
  }

  // --- 2. Wireless (Wi-Fi / BLE / NTP / MQTT) Controls ---
  $('btnWifiScan').onclick = async () => {
    if (!hook.isConnected()) return hook.sysLine(hook.t('msg.needConnect'), 'term-warn');
    const btn = $('btnWifiScan');
    btn.disabled = true;
    $('wifiApList').innerHTML = `<div class="iot-empty">Scanning 2.4 GHz...</div>`;
    try {
      const res = await fetch('/api/wireless/wifi/scan', { method: 'POST' });
      const data = await res.json();
      if (!res.ok) {
        $('wifiApList').innerHTML = `<div class="iot-empty">${esc(data.detail || 'Error')}</div>`;
        return;
      }
      const aps = data.aps || [];
      if (!aps.length) {
        $('wifiApList').innerHTML = `<div class="iot-empty">No 2.4 GHz APs found</div>`;
        return;
      }
      $('wifiApList').innerHTML = '';
      for (const ap of aps) {
        const row = document.createElement('div');
        row.className = 'iot-row';
        row.innerHTML = `${rssiBarsHtml(ap.rssi)}<span class="iot-row-name" title="${esc(ap.bssid)}">${esc(ap.ssid)}</span><span class="iot-row-meta">ch${ap.channel} ${ap.rssi}dBm ${esc(ap.auth)}</span>`;
        row.onclick = () => {
          $('wifiSsidInput').value = ap.ssid === '(hidden)' ? '' : ap.ssid;
          $('wifiPassInput').focus();
        };
        $('wifiApList').appendChild(row);
      }
    } catch (e) {
      $('wifiApList').innerHTML = `<div class="iot-empty">${esc(e)}</div>`;
    } finally {
      btn.disabled = false;
    }
  };

  $('btnWifiConnect').onclick = async () => {
    if (!hook.isConnected()) return hook.sysLine(hook.t('msg.needConnect'), 'term-warn');
    const ssid = $('wifiSsidInput').value.trim();
    const password = $('wifiPassInput').value;
    const save_kv = $('chkWifiSaveKv').checked;
    if (!ssid) return hook.sysLine('SSID is required (or click Use KV)', 'term-warn');
    const btn = $('btnWifiConnect');
    btn.disabled = true;
    try {
      const res = await fetch('/api/wireless/wifi/connect', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ssid, password, save_kv, from_kv: false }),
      });
      const data = await res.json();
      if (!res.ok) {
        hook.sysLine(data.detail || 'Wi-Fi connect failed', 'term-warn');
        return;
      }
      updateWirelessPills(data);
    } catch (e) {
      hook.sysLine(String(e), 'term-warn');
    } finally {
      btn.disabled = false;
    }
  };

  $('btnWifiConnectKv').onclick = async () => {
    if (!hook.isConnected()) return hook.sysLine(hook.t('msg.needConnect'), 'term-warn');
    const btn = $('btnWifiConnectKv');
    btn.disabled = true;
    try {
      const res = await fetch('/api/wireless/wifi/connect', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ssid: '', password: '', save_kv: false, from_kv: true }),
      });
      const data = await res.json();
      if (!res.ok) {
        hook.sysLine(data.detail || 'No saved Wi-Fi in KV', 'term-warn');
        return;
      }
      updateWirelessPills(data);
    } catch (e) {
      hook.sysLine(String(e), 'term-warn');
    } finally {
      btn.disabled = false;
    }
  };

  $('btnWifiOff').onclick = async () => {
    if (!hook.isConnected()) return hook.sysLine(hook.t('msg.needConnect'), 'term-warn');
    try {
      const res = await fetch('/api/wireless/wifi/off', { method: 'POST' });
      const data = await res.json();
      if (res.ok) updateWirelessPills(data);
      else hook.sysLine(data.detail || 'Error', 'term-warn');
    } catch (e) {
      hook.sysLine(String(e), 'term-warn');
    }
  };

  $('btnNtpSync').onclick = async () => {
    if (!hook.isConnected()) return hook.sysLine(hook.t('msg.needConnect'), 'term-warn');
    const btn = $('btnNtpSync');
    btn.disabled = true;
    try {
      const res = await fetch('/api/wireless/ntp', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ server: 'pool.ntp.org' }),
      });
      const data = await res.json();
      if (!res.ok) hook.sysLine(data.detail || 'NTP sync failed', 'term-warn');
    } catch (e) {
      hook.sysLine(String(e), 'term-warn');
    } finally {
      btn.disabled = false;
    }
  };

  $('btnBleScan').onclick = async () => {
    if (!hook.isConnected()) return hook.sysLine(hook.t('msg.needConnect'), 'term-warn');
    const btn = $('btnBleScan');
    btn.disabled = true;
    $('bleDevList').innerHTML = `<div class="iot-empty">Scanning BLE 5.0 (3000 ms)...</div>`;
    try {
      const res = await fetch('/api/wireless/ble/scan', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ duration_ms: 3000 }),
      });
      const data = await res.json();
      if (!res.ok) {
        $('bleDevList').innerHTML = `<div class="iot-empty">${esc(data.detail || 'Error')}</div>`;
        return;
      }
      const devs = data.devices || [];
      if (!devs.length) {
        $('bleDevList').innerHTML = `<div class="iot-empty">No BLE devices found</div>`;
        return;
      }
      $('bleDevList').innerHTML = '';
      for (const d of devs) {
        const row = document.createElement('div');
        row.className = 'iot-row';
        row.innerHTML = `${rssiBarsHtml(d.rssi)}<span class="iot-row-name">${esc(d.name)}</span><span class="iot-row-meta">${esc(d.addr)} ${d.rssi}dBm</span>`;
        $('bleDevList').appendChild(row);
      }
      // BLE scan disables Wi-Fi mutually exclusively; refresh pills
      const wRes = await fetch('/api/wireless/status');
      if (wRes.ok) updateWirelessPills(await wRes.json());
    } catch (e) {
      $('bleDevList').innerHTML = `<div class="iot-empty">${esc(e)}</div>`;
    } finally {
      btn.disabled = false;
    }
  };

  const btnBleAdvStart = $('btnBleAdvStart');
  if (btnBleAdvStart) {
    btnBleAdvStart.onclick = async () => {
      if (!hook.isConnected()) return hook.sysLine(hook.t('msg.needConnect'), 'term-warn');
      btnBleAdvStart.disabled = true;
      try {
        const name = ($('bleBeaconNameInput')?.value || 'MolyBeacon').trim();
        const interval_ms = parseInt($('bleBeaconIntervalInput')?.value || '200', 10) || 200;
        const res = await fetch('/api/wireless/ble/adv/start', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ name, interval_ms }),
        });
        const data = await res.json();
        if (!res.ok) {
          hook.sysLine(data.detail || 'BLE beacon start failed', 'term-warn');
          return;
        }
        if (data.wireless) updateWirelessPills(data.wireless);
      } catch (e) {
        hook.sysLine(String(e), 'term-warn');
      } finally {
        btnBleAdvStart.disabled = false;
      }
    };
  }

  const btnBleAdvStop = $('btnBleAdvStop');
  if (btnBleAdvStop) {
    btnBleAdvStop.onclick = async () => {
      if (!hook.isConnected()) return hook.sysLine(hook.t('msg.needConnect'), 'term-warn');
      btnBleAdvStop.disabled = true;
      try {
        const res = await fetch('/api/wireless/ble/adv/stop', { method: 'POST' });
        const data = await res.json();
        if (!res.ok) {
          hook.sysLine(data.detail || 'BLE beacon stop failed', 'term-warn');
          return;
        }
        if (data.wireless) updateWirelessPills(data.wireless);
      } catch (e) {
        hook.sysLine(String(e), 'term-warn');
      } finally {
        btnBleAdvStop.disabled = false;
      }
    };
  }

  $('btnMqttConnect').onclick = async () => {
    if (!hook.isConnected()) return hook.sysLine(hook.t('msg.needConnect'), 'term-warn');
    const btn = $('btnMqttConnect');
    btn.disabled = true;
    try {
      const host = $('mqttHostInput').value.trim();
      const defaultPort = host.startsWith('mqtts://') ? 8883 : 1883;
      const res = await fetch('/api/wireless/mqtt/connect', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          host,
          port: parseInt($('mqttPortInput').value, 10) || defaultPort,
          client_id: 'moly-studio',
          user: $('mqttUserInput').value.trim(),
          password: $('mqttPassInput').value,
        }),
      });
      const data = await res.json();
      if (!res.ok) hook.sysLine(data.detail || 'MQTT connect failed', 'term-warn');
      else updateWirelessPills(data);
    } catch (e) {
      hook.sysLine(String(e), 'term-warn');
    } finally {
      btn.disabled = false;
    }
  };

  $('btnMqttClose').onclick = async () => {
    if (!hook.isConnected()) return;
    try {
      const res = await fetch('/api/wireless/mqtt/close', { method: 'POST' });
      if (res.ok) updateWirelessPills(await res.json());
    } catch (_) {}
  };

  $('btnMqttPub').onclick = async () => {
    if (!hook.isConnected()) return hook.sysLine(hook.t('msg.needConnect'), 'term-warn');
    try {
      const res = await fetch('/api/wireless/mqtt/pub', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          topic: $('mqttTopicInput').value.trim(),
          payload: $('mqttPayloadInput').value,
        }),
      });
      const data = await res.json();
      if (!res.ok) hook.sysLine(data.detail || 'MQTT pub failed', 'term-warn');
    } catch (e) {
      hook.sysLine(String(e), 'term-warn');
    }
  };

  $('btnMqttSub').onclick = async () => {
    if (!hook.isConnected()) return hook.sysLine(hook.t('msg.needConnect'), 'term-warn');
    try {
      const res = await fetch('/api/wireless/mqtt/sub', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ topic: $('mqttTopicInput').value.trim() }),
      });
      const data = await res.json();
      if (!res.ok) hook.sysLine(data.detail || 'MQTT sub failed', 'term-warn');
    } catch (e) {
      hook.sysLine(String(e), 'term-warn');
    }
  };

  $('btnMqttRecv').onclick = async () => {
    if (!hook.isConnected()) return hook.sysLine(hook.t('msg.needConnect'), 'term-warn');
    const btn = $('btnMqttRecv');
    btn.disabled = true;
    try {
      const res = await fetch('/api/wireless/mqtt/recv', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ timeout_ms: 3000 }),
      });
      const data = await res.json();
      if (!res.ok) hook.sysLine(data.detail || 'MQTT recv failed', 'term-warn');
      else if (!data.received) hook.sysLine('MQTT inbox empty (3000 ms timeout)', 'term-sys');
    } catch (e) {
      hook.sysLine(String(e), 'term-warn');
    } finally {
      btn.disabled = false;
    }
  };

  // --- 3. LAN Wireless OTA Push (`POST /api/ota/push` or `.rs` -> `.mapp` wireless compile & push!) ---
  $('btnLanOta').onclick = async () => {
    const name = $('fileNameInput').value.trim();
    const content = $('scriptArea').value;
    const autorun = $('chkFileAutorun').checked;
    if (!name) return hook.sysLine(hook.t('msg.needFileName'), 'term-warn');

    const isRust = name.toLowerCase().endsWith('.rs');
    const btn = $('btnLanOta');
    btn.disabled = true;
    try {
      const url = isRust ? '/api/mapp/compile_push' : '/api/ota/push';
      const payload = isRust
        ? { name, source: content, mode: 'ota', lan_ip: studioInfo.lan_ip || null, autorun, run_after: true }
        : { name, content, lan_ip: studioInfo.lan_ip || null, autorun, run_after: false };
      const res = await fetch(url, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      const data = await res.json();
      if (!res.ok) {
        hook.sysLine(data.detail || 'LAN OTA push failed', 'term-warn');
        return;
      }
      if (data.staged_only) {
        hook.sysLine(`LAN OTA staged at ${data.ota_url} — run on board: ${data.cmd}`, 'term-sys');
      } else {
        hook.refreshFiles(true);
      }
    } catch (e) {
      hook.sysLine(String(e), 'term-warn');
    } finally {
      btn.disabled = false;
    }
  };

  // --- 4. Live JSONL Telemetry Stream Parser & HTML5 Canvas Waveform Chart ---
  function ingestTelemetryChunk(plainText) {
    if (telePaused || !plainText) return;
    teleLineBuf += plainText.replace(/\r\n/g, '\n').replace(/\r/g, '\n');
    if (teleLineBuf.length > 8192) teleLineBuf = teleLineBuf.slice(-4096);

    while (teleLineBuf.includes('\n')) {
      const idx = teleLineBuf.indexOf('\n');
      const line = teleLineBuf.slice(0, idx).trim();
      teleLineBuf = teleLineBuf.slice(idx + 1);
      if (!line.startsWith('{') || !line.endsWith('}')) continue;
      let obj;
      try {
        obj = JSON.parse(line);
      } catch (_) {
        continue;
      }
      if (typeof obj !== 'object' || obj === null) continue;
      if (!('ts_us' in obj) && !('ts_ms' in obj) && !('topic' in obj)) continue;

      const ts = obj.ts_us ?? obj.ts_ms ?? Date.now();
      const topic = obj.topic || 'evt';
      let added = false;

      for (const [k, v] of Object.entries(obj)) {
        if (k === 'ts_us' || k === 'ts_ms' || k === 'epoch_s' || k === 'topic') continue;
        let num = null;
        if (typeof v === 'number' && Number.isFinite(v)) {
          num = v;
        } else if (typeof v === 'string' && /^-?\d+(\.\d+)?$/.test(v.trim())) {
          num = parseFloat(v.trim());
        }
        if (num === null) continue;

        const key = k === 'val' ? topic : `${topic}.${k}`;
        if (!teleSeries.has(key)) {
          teleSeries.set(key, {
            color: COLORS[teleSeries.size % COLORS.length],
            points: [],
          });
        }
        const s = teleSeries.get(key);
        s.points.push({ t: ts, v: num });
        if (s.points.length > MAX_POINTS) s.points.shift();
        teleRows.push({ ts, topic, key, val: num });
        if (teleRows.length > 2000) teleRows.shift();
        added = true;
      }

      if (added) {
        teleCount += 1;
        $('teleCountBadge').textContent = String(teleCount);
        $('teleStatusText').textContent = `${teleCount} pts · ${teleSeries.size} ch`;
        renderTelemetryChart();
      }
    }
  }

  function renderTelemetryChart() {
    const canvas = $('teleCanvas');
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    const w = Math.max(200, Math.floor(rect.width || 300));
    const h = Math.max(110, Math.floor(rect.height || 140));
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
    }

    const ctx = canvas.getContext('2d');
    ctx.fillStyle = '#060a13';
    ctx.fillRect(0, 0, w, h);

    // Subtle grid lines
    ctx.strokeStyle = '#152036';
    ctx.lineWidth = 1;
    for (let i = 1; i <= 3; i++) {
      const y = Math.round((h * i) / 4) + 0.5;
      ctx.beginPath();
      ctx.moveTo(0, y);
      ctx.lineTo(w, y);
      ctx.stroke();
    }

    if (teleSeries.size === 0) {
      ctx.fillStyle = '#64748b';
      ctx.font = '11px monospace';
      ctx.fillText('Run evt::kv("sensor","temp",21.5) to plot live curves', 10, Math.floor(h / 2));
      $('teleLegend').innerHTML = '';
      return;
    }

    let minV = Infinity;
    let maxV = -Infinity;
    for (const s of teleSeries.values()) {
      for (const p of s.points) {
        if (p.v < minV) minV = p.v;
        if (p.v > maxV) maxV = p.v;
      }
    }
    if (minV === maxV) {
      minV -= 1;
      maxV += 1;
    }
    const padY = (maxV - minV) * 0.1;
    minV -= padY;
    maxV += padY;

    const padL = 36;
    const padR = 8;
    const padT = 10;
    const padB = 10;
    const plotW = Math.max(20, w - padL - padR);
    const plotH = Math.max(20, h - padT - padB);

    // Y-axis labels
    ctx.fillStyle = '#64748b';
    ctx.font = '10px monospace';
    ctx.fillText(maxV.toFixed(1), 3, padT + 7);
    ctx.fillText(((maxV + minV) / 2).toFixed(1), 3, Math.floor(h / 2) + 3);
    ctx.fillText(minV.toFixed(1), 3, h - padB);

    const legendParts = [];
    for (const [key, s] of teleSeries.entries()) {
      const pts = s.points;
      if (!pts.length) continue;
      ctx.strokeStyle = s.color;
      ctx.lineWidth = 1.8;
      ctx.beginPath();
      for (let i = 0; i < pts.length; i++) {
        const x = padL + (pts.length === 1 ? plotW : (i / (pts.length - 1)) * plotW);
        const y = padT + (1 - (pts[i].v - minV) / (maxV - minV)) * plotH;
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.stroke();

      const last = pts[pts.length - 1].v;
      legendParts.push(
        `<span class="tele-item"><span class="tele-swatch" style="background:${s.color}"></span>${esc(key)}: <b>${last}</b></span>`
      );
    }
    $('teleLegend').innerHTML = legendParts.join('');
  }

  $('btnTelePause').onclick = () => {
    telePaused = !telePaused;
    $('btnTelePause').textContent = telePaused ? '▶' : hook.t('iot.telePause');
  };

  $('btnTeleClear').onclick = () => {
    teleSeries.clear();
    teleRows = [];
    teleCount = 0;
    $('teleCountBadge').textContent = '0';
    $('teleStatusText').textContent = hook.t('iot.teleWaiting');
    renderTelemetryChart();
  };

  $('btnTeleExport').onclick = () => {
    const csv = ['ts,topic,series,value', ...teleRows.map((r) => `${r.ts},${r.topic},${r.key},${r.val}`)].join('\n');
    const blob = new Blob([csv], { type: 'text/csv;charset=utf-8' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = `moly-telemetry-${new Date().toISOString().replace(/[:.]/g, '-')}.csv`;
    a.click();
    URL.revokeObjectURL(a.href);
  };

  // --- Multi-Board 3-ISA Virtual Crossbar Bus & MolyLink Cluster ---
  function renderClusterStatus(st) {
    if (!$('clusterMetaText')) return;
    if (!st || !st.running) {
      $('clusterMetaText').textContent = 'Idle — click Start to bridge ESP32-C3 + ARM Cortex-M3 + SiFive RV64';
      $('clusterNodeList').innerHTML = '';
      return;
    }
    $('clusterMetaText').textContent = `ONLINE · Virtual Crossbar: ${st.bus_bytes || 0} B · ${st.bus_frames || 0} MolyLink frames`;
    const list = $('clusterNodeList');
    list.innerHTML = '';
    for (const n of st.nodes || []) {
      const row = document.createElement('div');
      row.className = 'iot-row';
      row.innerHTML = `<span class="iot-row-name">${n.online ? '🟢' : '🔴'} <b>${esc(n.id)}</b> (${esc(n.role)})</span><span class="iot-row-meta">${esc(n.arch)}</span>`;
      row.onclick = () => {
        if ($('clusterNodeSelect')) $('clusterNodeSelect').value = n.id;
      };
      list.appendChild(row);
    }
    if (st.log && st.log.length && $('clusterLog')) {
      $('clusterLog').textContent = st.log.join('\n');
      $('clusterLog').scrollTop = $('clusterLog').scrollHeight;
    }
  }

  async function refreshClusterStatus() {
    try {
      const r = await fetch('/api/cluster/status');
      if (r.ok) renderClusterStatus(await r.json());
    } catch (_) {}
  }

  if ($('btnClusterStart')) {
    $('btnClusterStart').onclick = async () => {
      const btn = $('btnClusterStart');
      btn.disabled = true;
      $('clusterLog').textContent = 'Booting 3-ISA QEMU cluster (ESP32-C3 + ARM Cortex-M3 + SiFive U540)...';
      try {
        const r = await fetch('/api/cluster/start', { method: 'POST' });
        const d = await r.json();
        if (!r.ok) {
          $('clusterLog').textContent = d.detail || 'Cluster start failed';
        } else {
          renderClusterStatus(d);
        }
      } catch (e) {
        $('clusterLog').textContent = String(e);
      } finally {
        btn.disabled = false;
      }
    };
  }

  if ($('btnClusterStop')) {
    $('btnClusterStop').onclick = async () => {
      try {
        const r = await fetch('/api/cluster/stop', { method: 'POST' });
        if (r.ok) renderClusterStatus(await r.json());
      } catch (_) {}
    };
  }

  async function runClusterRpc(node, command) {
    if (!command.trim()) return;
    try {
      const r = await fetch('/api/cluster/cmd', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ node, command }),
      });
      const d = await r.json();
      if (!r.ok) {
        $('clusterLog').textContent = d.detail || 'RPC failed';
      } else if (d.cluster) {
        renderClusterStatus(d.cluster);
      }
    } catch (e) {
      $('clusterLog').textContent = String(e);
    }
  }

  if ($('btnClusterSend')) {
    $('btnClusterSend').onclick = () =>
      runClusterRpc($('clusterNodeSelect').value, $('clusterCmdInput').value);
  }
  document.querySelectorAll('.cluster-quick').forEach((btn) => {
    btn.onclick = () => {
      const nd = btn.dataset.node || 'esp32c3';
      const cm = btn.dataset.cmd || '';
      if ($('clusterNodeSelect')) $('clusterNodeSelect').value = nd;
      if ($('clusterCmdInput')) $('clusterCmdInput').value = cm;
      runClusterRpc(nd, cm);
    };
  });

  // Wire into main app.js hooks
  hook.onConnected = () => {
    setTimeout(probeBoardAndWireless, 900);
  };
  hook.onDisconnected = () => {
    applyBoardCapabilities(null);
  };
  hook.onRxPlain = ingestTelemetryChunk;
  hook.onTabActivated = (tab) => {
    if (tab === 'telemetry') {
      setTimeout(renderTelemetryChart, 30);
    } else if (tab === 'cluster') {
      refreshClusterStatus();
    } else if (tab === 'wireless' && hook.isConnected()) {
      if (boardInfo && !(boardInfo.caps || []).includes('Wi-Fi')) {
        updateWirelessPills({ wifi: { supported: false }, mqtt: { supported: false } });
      } else {
        fetch('/api/wireless/status')
          .then((r) => (r.ok ? r.json() : null))
          .then((d) => d && updateWirelessPills(d))
          .catch(() => {});
      }
    }
  };

  // Initial info fetch for LAN IP
  fetch('/api/info')
    .then((r) => (r.ok ? r.json() : null))
    .then((d) => {
      if (d) {
        studioInfo = d;
        $('btnLanOta').title = `LAN HTTP OTA: http://${d.lan_ip}:${d.studio_port}/ota/<filename>`;
      }
    })
    .catch(() => {});

  renderTelemetryChart();
})();
