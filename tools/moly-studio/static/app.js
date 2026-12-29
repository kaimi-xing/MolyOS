(() => {
  const $ = (id) => document.getElementById(id);
  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');

  // --- 多语言字典（中 / 日 / 英）；OS 快捷指令与内核始终保持纯英文 ---
  const I18N = {
    zh: {
      htmlLang: 'zh-CN',
      pageTitle: 'Moly Studio — Moly OS 硬件工作台',
      sysTag: 'Studio',
      'brand.sub': '跨架构物联网抢占式操作系统工作台（RISC-V 32/64 · ARM Cortex-M）',
      'sidebar.toggle': '收起 / 展开侧边栏 (Ctrl+B)',
      'sidebar.collapse': '收起侧边栏 (Ctrl+B)',
      'sidebar.expand': '展开侧边栏 (Ctrl+B)',
      'top.buildWsl': '本地编译 (WSL2)',
      'top.building': '编译中...',
      'top.buildWslTitle': '在 WSL2 中重新编译内核固件 (run.sh --build-only)',
      'top.qemuStart': '启动 QEMU',
      'top.qemuStop': '停止 QEMU',
      'top.qemuTitle': '启动或停止本地 WSL2 乐鑫 QEMU 仿真器',
      'conn.title': '1. 设备连接',
      'conn.tabSerial': '真机 COM',
      'conn.tabTcp': '本地 QEMU',
      'conn.portLabel': '串口号（Windows COM）',
      'conn.refreshPortsTitle': '重新扫描 COM 串口',
      'conn.portHintInit': '请用 USB-C 线插入 XIAO ESP32-C3，然后点击 ↻ 刷新',
      'conn.portNone': '（未检测到串口设备）',
      'conn.portNoneHint': '未检测到 USB 串口设备 —— 请插入 XIAO ESP32-C3 并点击 ↻',
      'conn.portChoose': '请选择一个 COM 口进行连接或烧录',
      'conn.portScanErr': '扫描串口出错：{err}',
      'conn.baudLabel': '波特率',
      'conn.baudDefault': '115200（默认）',
      'conn.autoReconnect': '断线自动重连',
      'conn.autoReconnectTitle': '板子执行 reboot 重启时自动等待并重连串口',
      'conn.connect': '连接串口',
      'conn.disconnect': '断开连接',
      'conn.hwReset': '硬件复位',
      'conn.hwResetTitle': '通过 RTS 脉冲触发硬件复位',
      'conn.hostLabel': '主机地址',
      'conn.tcpPortLabel': '端口',
      'conn.disconnected': '未连接',
      'conn.connectedSerial': '已连接 {target} @ {baud}',
      'conn.connectedQemu': '已连接 QEMU {target}',
      'qemu.boardLabel': '目标架构 / 仿真板卡',
      'qemu.stoppedHint': 'QEMU 仿真器：未运行',
      'qemu.runningHint': 'QEMU 仿真器：运行中 127.0.0.1:{port} (PID {pid})',
      'qemu.startAndConnect': '一键启动并连接 QEMU',
      'qemu.connectOnly': '仅连接',
      'flash.title': '2. 内核固件烧录',
      'flash.fwLabel': '选择内核镜像（日常开发直接用下方 MolyFS 上传即可）',
      'flash.fwNone': '（未找到固件 —— 请先点击「本地编译」）',
      'flash.fwNoneHint': '点击右上角「本地编译 (WSL2)」生成 build/moly-esp32c3-flash.bin',
      'flash.fwMeta': '大小 {kb} KiB | 更新于 {mod}',
      'flash.fwErr': '读取固件列表失败：{err}',
      'flash.baudLabel': '烧录波特率',
      'flash.baudFast': '460800（高速推荐）',
      'flash.baudSafe': '115200（稳定保底）',
      'flash.baudTurbo': '921600（极速）',
      'flash.postConnect': '烧录后自动连串口',
      'flash.erase': '全片擦除',
      'flash.eraseTitle': '烧录前清空整片 Flash（会同时清除 KV 与 MolyFS 文件）',
      'flash.btn': '⚡ 一键烧录到 ESP32-C3',
      'flash.done': '✓ 已成功',
      'flash.fail': '✕ 失败',
      'flash.logOk': '[烧录] 成功：{msg}',
      'flash.logFail': '[烧录] 失败：{msg}',
      'flash.noPort': '[烧录] 错误：未选择 COM 口。请插入 XIAO ESP32-C3 并点击 ↻ 刷新。',
      'flash.noFw': '[烧录] 错误：未选择固件文件。',
      'flash.wsErr': '[烧录] WebSocket 连接异常。',
      'gh.title': '3. GitHub 版本更新',
      'gh.unchecked': '未检查',
      'gh.checking': '检查中...',
      'gh.failed': '失败',
      'gh.connected': '已连通',
      'gh.netErr': '网络异常',
      'gh.updateAvail': '有新版本 {tag}',
      'gh.upToDate': '已是最新 {tag}',
      'gh.repoLabel': 'GitHub 仓库（owner/repo）',
      'gh.check': '检查更新',
      'gh.intro': '点击<b>检查更新</b>拉取 GitHub Releases 最新版本，并可一键下载官方 <code>.bin</code> 固件直接烧录。',
      'gh.querying': '正在查询 GitHub 仓库 {repo}...',
      'gh.connectedNoRel': '已连通 <b>{repo}</b>（本地版本：<code>{local}</code>）',
      'gh.verLine': '<b>{name}</b>（远程 <code>{tag}</code> / 本地 <code>{local}</code>）',
      'gh.noBin': '该 Release 暂未附带 .bin 固件文件。',
      'gh.dlBtn': '下载固件',
      'gh.dlIng': '下载中...',
      'gh.dlOk': '已下载',
      'gh.dlFail': '下载失败',
      'gh.dlErr': '下载出错',
      'gh.reqErr': '请求出错：{err}',
      'log.title': '编译 / 烧录日志',
      'log.ready': '就绪。编译固件或烧录过程日志将实时显示在这里。',
      'common.refresh': '刷新',
      'common.clear': '清空',
      'split.sidebar': '拖拽调整侧边栏宽度（双击重置）',
      'split.vertical': '上下拖拽调整终端与编辑器高度（双击重置）',
      'split.explorer': '左右拖拽调整文件栏宽度（双击重置）',
      'term.quickCmds': '快捷指令：',
      'term.ctrlCTitle': '发送 Ctrl+C (0x03) 立即打断前台死循环',
      'term.autoScroll': '自动滚屏',
      'term.clear': '清屏',
      'term.exportLog': '导出日志',
      'term.modeText': '文本',
      'term.cmdPlaceholder': '输入命令或直接粘贴多行指令（支持自动分行顺序执行），回车发送，↑/↓ 历史...',
      'term.send': '发送',
      'fs.tabFiles': '文件',
      'fs.tabTasks': '任务',
      'iot.tabWireless': '无线',
      'iot.tabTelemetry': '图表',
      'iot.tabCluster': '集群',
      'iot.clusterStart': '启动3板集群',
      'iot.clusterStop': '停止',
      'iot.wifiScan': '扫描',
      'iot.ntpSync': 'NTP 对时',
      'iot.wifiOff': '关闭',
      'iot.saveKv': '存至 KV',
      'iot.wifiConnectKv': '连已存 KV',
      'iot.wifiConnect': '安全连接',
      'iot.bleScan': '扫描蓝牙',
      'iot.bleHint': '点击扫描发现周边 BLE 广播设备',
      'iot.bleAdvStart': '广播',
      'iot.bleAdvStop': '停播',
      'iot.mqttConnect': '连接',
      'iot.mqttClose': '断开',
      'iot.mqttPub': '发布 Pub',
      'iot.mqttSub': '订阅 Sub',
      'iot.mqttRecv': '拉取 Recv',
      'iot.teleWaiting': '监听 JSONL 事件流...',
      'iot.telePause': '暂停',
      'ed.lanOta': '📡 LAN OTA',
      'ed.lanOtaTitle': '通过本机局域网 HTTP 无线推送到板载 Flash（支持拔线更新）',
      'tpl.wifi_dht20_bucket': 'wifi_dht20_bucket.moly（Wi-Fi + NTP + 云端 CSV 上传）',
      'tpl.mqtt_cloud_control': 'mqtt_cloud_control.moly（MQTT 双向云控 LED/舵机）',
      'tpl.ble_wifi_batch': 'ble_wifi_batch.moly（科研分时采集：BLE RSSI → MolyFS → Wi-Fi 上报）',
      'tpl.rust_hello_mapp': '🦀 hello.rs（标准 Rust → 跨架构 Wasm32 .mapp）',
      'tpl.rust_sensor_mapp': '🦀 dht20_rust.rs（标准 Rust I2C DHT20 遥测 .mapp）',
      'tpl.rust_mesh_mapp': '🦀 mesh_node.rs（标准 Rust 跨芯片自组织节点 .mapp）',
      'tpl.rust_field_mapp': '🦀 field_node.rs（标准 Rust 离线环形缓存 + HTTPS TLS 1.3 .mapp）',
      'ed.compileMapp': '🦀 编译运行 .mapp',
      'ed.compileMappTitle': '调用本机或 WSL2 的 cargo 将标准 Rust 编译成跨架构 .mapp 并直接热运行',
      'fs.newBtn': '+ 新建',
      'fs.newTitle': '新建空白 .moly 文件',
      'fs.refreshTitle': '同步板载文件与任务状态',
      'fs.clickToEdit': '点击文件名编辑',
      'fs.usage': '{used}/{max} 文件 · {kb} KiB',
      'fs.emptyDisconnected': '连接设备后点击 ↻ 查看板载 Flash 文件',
      'fs.emptyBoard': '板载 Flash 暂无文件<br/>在右侧写完代码点「⬆ 上传」即可',
      'fs.badgeRun': '运行',
      'fs.badgePaused': '暂停',
      'fs.badgeKernel': '内核',
      'fs.btnAuto': '自启',
      'fs.autoOnTitle': '已开启开机自启（点击关闭）',
      'fs.autoOffTitle': '点击设为开机自启',
      'fs.runTitle': '后台并发运行 {name}',
      'fs.pauseTitle': '暂停 {name}',
      'fs.resumeTitle': '恢复 {name}',
      'fs.stopTitle': '停止运行中的 {name}',
      'fs.delTitle': '从板载 Flash 删除 {name}',
      'tasks.summaryIdle': '实时任务控制',
      'tasks.summary': '用户任务 {user} 个 · 共 {total} 个',
      'tasks.stopAll': '■ 全部停止',
      'tasks.stopAllTitle': '停止全部用户程序（不影响系统内核任务）',
      'tasks.emptyDisconnected': '连接设备后查看正在运行的任务',
      'tasks.emptyNone': '暂无任务信息',
      'tasks.stack': '栈',
      'tasks.pauseId': '暂停任务 #{id}',
      'tasks.resumeId': '恢复任务 #{id}',
      'tasks.killId': '停止并销毁任务 #{id}',
      'ed.filePlaceholder': '文件名，如 app.moly',
      'ed.autorun': '开机自启',
      'ed.autorunTitle': '勾选后通电开机自动在后台并发启动此程序',
      'ed.upload': '⬆ 上传',
      'ed.uploadTitle': '写入板载 Flash（免重烧内核）',
      'ed.uploadRun': '▶ 上传并运行',
      'ed.uploadRunTitle': '写入板载 Flash 并立刻后台运行',
      'ed.export': '导出',
      'ed.exportTitle': '保存为电脑本地 .moly 文件',
      'ed.tempRun': '临时运行',
      'ed.tempRunTitle': '不写入 Flash，自动进入 repl 并逐行临时运行',
      'ed.codePlaceholder': '// Write .moly program (fn / bitwise / hex::byte / try-catch / fs / gpio / pwm / i2c / adc)...',
      'tpl.choose': '— 载入 .moly 模板 —',
      'tpl.full_house': 'full_house.moly（8 外设全家桶联动）',
      'tpl.led_blink': 'led_blink.moly（红/绿/黄灯并发）',
      'tpl.ir_servo': 'ir_servo.moly（红外测距控舵机 D0→D3）',
      'tpl.dht20_monitor': 'dht20_monitor.moly（DHT20 温湿度监测）',
      'tpl.dht20_logger': 'dht20_logger.moly（防断线记录 CSV 日志）',
      'tpl.servo_sweep': 'servo_sweep.moly（SG90 往复扫动 D3）',
      'tpl.smart_room': 'smart_room.moly（综合三合一演示）',
      'msg.needConnect': '请先连接真机 COM 串口或本地 QEMU。',
      'msg.needPort': '请先插上开发板并选择一个 COM 串口。',
      'msg.needFileName': '请先填写文件名（如 full_house.moly）。',
      'msg.pastedLines': '检测到多行粘贴，正按顺序逐行发送 {n} 条指令...',
      'msg.downloaded': '已从板载 Flash 读取 {name} ({size} B, CRC32={crc})',
      'msg.stoppedAll': '已停止全部 {n} 个用户任务',
      'msg.noUserTasks': '当前没有运行中的用户任务',
      'msg.errGeneric': '操作失败：{err}',
      'msg.qemuStarting': '[QEMU] 正在启动 WSL2 乐鑫 QEMU (TCP 127.0.0.1:{port})...',
      'msg.qemuReady': '[QEMU] 启动就绪：127.0.0.1:{port} (PID {pid})',
      'msg.qemuFail': '[QEMU] 启动失败，WSL2 输出：\n{logs}',
      'msg.qemuStopped': '[QEMU] 仿真器已停止。',
      'msg.buildOk': '[编译] {msg}',
      'msg.buildErr': '[编译] 错误：{msg}',
      'msg.ghSaved': '[GitHub] 已保存固件 {name} ({size} B)',
    },

    ja: {
      htmlLang: 'ja',
      pageTitle: 'Moly Studio — Moly OS ハードウェアワークベンチ',
      sysTag: 'Studio',
      'brand.sub': 'クロスアーキテクチャ IoT プリエンプティブ OS ワークベンチ',
      'sidebar.toggle': 'サイドバー開閉 (Ctrl+B)',
      'sidebar.collapse': 'サイドバーを閉じる (Ctrl+B)',
      'sidebar.expand': 'サイドバーを開く (Ctrl+B)',
      'top.buildWsl': 'ローカルビルド (WSL2)',
      'top.building': 'ビルド中...',
      'top.buildWslTitle': 'WSL2 でカーネルファームウェアを再ビルド (run.sh --build-only)',
      'top.qemuStart': 'QEMU 起動',
      'top.qemuStop': 'QEMU 停止',
      'top.qemuTitle': 'ローカル WSL2 Espressif QEMU エミュレータを起動 / 停止',
      'conn.title': '1. デバイス接続',
      'conn.tabSerial': '実機 COM',
      'conn.tabTcp': 'ローカル QEMU',
      'conn.portLabel': 'シリアルポート (Windows COM)',
      'conn.refreshPortsTitle': 'COM ポートを再スキャン',
      'conn.portHintInit': 'USB-C で XIAO ESP32-C3 を接続し、↻ で更新してください',
      'conn.portNone': '（シリアルポート未検出）',
      'conn.portNoneHint': 'USB シリアルが見つかりません — XIAO ESP32-C3 を接続して ↻ を押してください',
      'conn.portChoose': '接続・書き込み先の COM ポートを選択してください',
      'conn.portScanErr': 'ポートスキャンエラー：{err}',
      'conn.baudLabel': 'ボーレート',
      'conn.baudDefault': '115200（既定）',
      'conn.autoReconnect': '自動再接続',
      'conn.autoReconnectTitle': 'reboot 実行時にシリアル切断を検知して自動で再接続します',
      'conn.connect': '接続',
      'conn.disconnect': '切断',
      'conn.hwReset': 'ハードリセット',
      'conn.hwResetTitle': 'RTS パルスでハードウェアリセットを実行',
      'conn.hostLabel': 'ホスト',
      'conn.tcpPortLabel': 'ポート',
      'conn.disconnected': '未接続',
      'conn.connectedSerial': '接続済 {target} @ {baud}',
      'conn.connectedQemu': 'QEMU 接続済 {target}',
      'qemu.boardLabel': 'ターゲット構成 / QEMU ボード',
      'qemu.stoppedHint': 'QEMU エミュレータ：停止中',
      'qemu.runningHint': 'QEMU エミュレータ：稼働中 127.0.0.1:{port} (PID {pid})',
      'qemu.startAndConnect': 'QEMU を起動して接続',
      'qemu.connectOnly': '接続のみ',
      'flash.title': '2. ファームウェア書き込み',
      'flash.fwLabel': 'カーネルイメージ選択（日常開発は下の MolyFS 転送で OK）',
      'flash.fwNone': '（ファームウェアなし — 先に「ローカルビルド」を実行）',
      'flash.fwNoneHint': '右上の「ローカルビルド (WSL2)」で build/moly-esp32c3-flash.bin を生成します',
      'flash.fwMeta': 'サイズ {kb} KiB | 更新 {mod}',
      'flash.fwErr': 'ファームウェア一覧の取得に失敗：{err}',
      'flash.baudLabel': '書き込み速度',
      'flash.baudFast': '460800（高速・推奨）',
      'flash.baudSafe': '115200（安定）',
      'flash.baudTurbo': '921600（最速）',
      'flash.postConnect': '書き込み後に自動接続',
      'flash.erase': '全消去',
      'flash.eraseTitle': '書き込み前に Flash 全体を消去（KV と MolyFS も消去されます）',
      'flash.btn': '⚡ ESP32-C3 へワンクリック書き込み',
      'flash.done': '✓ 完了',
      'flash.fail': '✕ 失敗',
      'flash.logOk': '[書込] 成功：{msg}',
      'flash.logFail': '[書込] 失敗：{msg}',
      'flash.noPort': '[書込] エラー：COM ポート未選択。XIAO ESP32-C3 を接続し ↻ を押してください。',
      'flash.noFw': '[書込] エラー：ファームウェアが選択されていません。',
      'flash.wsErr': '[書込] WebSocket 接続エラー。',
      'gh.title': '3. GitHub アップデート',
      'gh.unchecked': '未確認',
      'gh.checking': '確認中...',
      'gh.failed': '失敗',
      'gh.connected': '接続済',
      'gh.netErr': '通信エラー',
      'gh.updateAvail': '新版あり {tag}',
      'gh.upToDate': '最新 {tag}',
      'gh.repoLabel': 'GitHub リポジトリ (owner/repo)',
      'gh.check': '更新確認',
      'gh.intro': '<b>更新確認</b>で GitHub Releases の最新版を取得し、公式 <code>.bin</code> をダウンロードしてすぐ書き込めます。',
      'gh.querying': 'GitHub リポジトリ {repo} を照会中...',
      'gh.connectedNoRel': '<b>{repo}</b> に接続済（ローカル版：<code>{local}</code>）',
      'gh.verLine': '<b>{name}</b>（リモート <code>{tag}</code> / ローカル <code>{local}</code>）',
      'gh.noBin': 'この Release には .bin ファイルが添付されていません。',
      'gh.dlBtn': 'ダウンロード',
      'gh.dlIng': '取得中...',
      'gh.dlOk': '取得済',
      'gh.dlFail': '失敗',
      'gh.dlErr': 'エラー',
      'gh.reqErr': 'リクエスト失敗：{err}',
      'log.title': 'ビルド / 書き込みログ',
      'log.ready': '待機中。ビルドや書き込みの進捗ログがここに表示されます。',
      'common.refresh': '更新',
      'common.clear': 'クリア',
      'split.sidebar': 'ドラッグでサイドバー幅を変更（ダブルクリックで初期化）',
      'split.vertical': '上下ドラッグでターミナルとエディタの高さを調整（ダブルクリックで初期化）',
      'split.explorer': '左右ドラッグでファイル欄の幅を調整（ダブルクリックで初期化）',
      'term.quickCmds': 'クイックコマンド：',
      'term.ctrlCTitle': 'Ctrl+C (0x03) を送信してフォアグラウンド実行を即時中断',
      'term.autoScroll': '自動スクロール',
      'term.clear': '画面消去',
      'term.exportLog': 'ログ保存',
      'term.modeText': 'テキスト',
      'term.cmdPlaceholder': 'コマンド入力、または複数行をそのまま貼付（自動改行・順次実行）、Enter送信、↑/↓履歴...',
      'term.send': '送信',
      'fs.tabFiles': 'ファイル',
      'fs.tabTasks': 'タスク',
      'iot.tabWireless': '無線',
      'iot.tabTelemetry': '波形',
      'iot.tabCluster': 'クラスタ',
      'iot.clusterStart': '3板クラスタ起動',
      'iot.clusterStop': '停止',
      'iot.wifiScan': 'スキャン',
      'iot.ntpSync': 'NTP 同期',
      'iot.wifiOff': 'OFF',
      'iot.saveKv': 'KV 保存',
      'iot.wifiConnectKv': 'KV 接続',
      'iot.wifiConnect': '安全接続',
      'iot.bleScan': 'BLE 検索',
      'iot.bleHint': 'スキャンを押して周囲の BLE デバイスを検出',
      'iot.bleAdvStart': '発信',
      'iot.bleAdvStop': '停止',
      'iot.mqttConnect': '接続',
      'iot.mqttClose': '切断',
      'iot.mqttPub': '送信 Pub',
      'iot.mqttSub': '購読 Sub',
      'iot.mqttRecv': '受信 Recv',
      'iot.teleWaiting': 'JSONL イベント待機中...',
      'iot.telePause': '一時停止',
      'ed.lanOta': '📡 LAN OTA',
      'ed.lanOtaTitle': 'PC の LAN HTTP 経由で無線 OTA 配信（ケーブルレス更新対応）',
      'tpl.wifi_dht20_bucket': 'wifi_dht20_bucket.moly（Wi-Fi + NTP + クラウド CSV 送信）',
      'tpl.mqtt_cloud_control': 'mqtt_cloud_control.moly（MQTT 双方向クラウド制御）',
      'tpl.ble_wifi_batch': 'ble_wifi_batch.moly（時分割 BLE RSSI 収集 → MolyFS → Wi-Fi 一括送信）',
      'tpl.rust_hello_mapp': '🦀 hello.rs（標準 Rust → クロス ISA Wasm32 .mapp）',
      'tpl.rust_sensor_mapp': '🦀 dht20_rust.rs（標準 Rust I2C DHT20 計測 .mapp）',
      'tpl.rust_mesh_mapp': '🦀 mesh_node.rs（標準 Rust クロスチップ自律ノード .mapp）',
      'tpl.rust_field_mapp': '🦀 field_node.rs（標準 Rust オフラインリングバッファ + HTTPS TLS 1.3 .mapp）',
      'ed.compileMapp': '🦀 ビルド実行 .mapp',
      'ed.compileMappTitle': 'ローカル / WSL2 の cargo で標準 Rust を Wasm32 .mapp にビルドして即時実行',
      'fs.newBtn': '+ 新規',
      'fs.newTitle': '新規 .moly ファイルを作成',
      'fs.refreshTitle': '本体ファイルとタスク状態を同期',
      'fs.clickToEdit': 'ファイル名クリックで編集',
      'fs.usage': '{used}/{max} 件 · {kb} KiB',
      'fs.emptyDisconnected': 'デバイス接続後に ↻ で Flash 内ファイルを表示',
      'fs.emptyBoard': 'Flash にファイルがありません<br/>右のエディタで書いて「⬆ 転送」してください',
      'fs.badgeRun': '実行',
      'fs.badgePaused': '一時停止',
      'fs.badgeKernel': 'カーネル',
      'fs.btnAuto': '自動',
      'fs.autoOnTitle': '起動時自動実行 ON（クリックで解除）',
      'fs.autoOffTitle': 'クリックで起動時自動実行を ON',
      'fs.runTitle': '{name} をバックグラウンド実行',
      'fs.pauseTitle': '{name} を一時停止',
      'fs.resumeTitle': '{name} を再開',
      'fs.stopTitle': '実行中の {name} を停止',
      'fs.delTitle': 'Flash から {name} を削除',
      'tasks.summaryIdle': 'リアルタイムタスク管理',
      'tasks.summary': 'ユーザ {user} 件 · 合計 {total} 件',
      'tasks.stopAll': '■ 全停止',
      'tasks.stopAllTitle': '全ユーザプログラムを停止（カーネル保護タスクは維持）',
      'tasks.emptyDisconnected': 'デバイス接続後に実行中タスクを表示',
      'tasks.emptyNone': 'タスク情報なし',
      'tasks.stack': 'スタック',
      'tasks.pauseId': 'タスク #{id} を一時停止',
      'tasks.resumeId': 'タスク #{id} を再開',
      'tasks.killId': 'タスク #{id} を停止・破棄',
      'ed.filePlaceholder': 'ファイル名 (例: app.moly)',
      'ed.autorun': '自動起動',
      'ed.autorunTitle': 'ON にすると電源投入時にバックグラウンドで自動実行します',
      'ed.upload': '⬆ 転送',
      'ed.uploadTitle': '本体 Flash へ保存（カーネル再書込不要）',
      'ed.uploadRun': '▶ 転送して実行',
      'ed.uploadRunTitle': '本体 Flash へ保存して即バックグラウンド実行',
      'ed.export': '保存',
      'ed.exportTitle': 'PC にローカル .moly ファイルとして保存',
      'ed.tempRun': '一時実行',
      'ed.tempRunTitle': 'Flash に保存せず、自動で repl に入り順次実行',
      'ed.codePlaceholder': '// Write .moly program (fn / bitwise / hex::byte / try-catch / fs / gpio / pwm / i2c / adc)...',
      'tpl.choose': '— .moly テンプレート読込 —',
      'tpl.full_house': 'full_house.moly（8 デバイス全部入り連携）',
      'tpl.led_blink': 'led_blink.moly（赤・緑・黄 LED 並列点滅）',
      'tpl.ir_servo': 'ir_servo.moly（赤外線距離→サーボ D0→D3）',
      'tpl.dht20_monitor': 'dht20_monitor.moly（DHT20 温湿度モニタ）',
      'tpl.dht20_logger': 'dht20_logger.moly（耐障害 CSV ロガー）',
      'tpl.servo_sweep': 'servo_sweep.moly（SG90 サーボ往復 D3）',
      'tpl.smart_room': 'smart_room.moly（3-in-1 総合デモ）',
      'msg.needConnect': '先に実機 COM ポートまたはローカル QEMU に接続してください。',
      'msg.needPort': '先にボードを接続して COM ポートを選択してください。',
      'msg.needFileName': 'ファイル名を入力してください（例: full_house.moly）。',
      'msg.pastedLines': '複数行ペーストを検知：{n} 行を順番に送信中...',
      'msg.downloaded': '本体 Flash から {name} を読込 ({size} B, CRC32={crc})',
      'msg.stoppedAll': '全 {n} 件のユーザタスクを停止しました',
      'msg.noUserTasks': '現在実行中のユーザタスクはありません',
      'msg.errGeneric': 'エラー：{err}',
      'msg.qemuStarting': '[QEMU] WSL2 Espressif QEMU 起動中 (TCP 127.0.0.1:{port})...',
      'msg.qemuReady': '[QEMU] 起動完了：127.0.0.1:{port} (PID {pid})',
      'msg.qemuFail': '[QEMU] 起動失敗、WSL2 出力：\n{logs}',
      'msg.qemuStopped': '[QEMU] エミュレータを停止しました。',
      'msg.buildOk': '[ビルド] {msg}',
      'msg.buildErr': '[ビルド] エラー：{msg}',
      'msg.ghSaved': '[GitHub] ファームウェア保存完了 {name} ({size} B)',
    },

    en: {
      htmlLang: 'en',
      pageTitle: 'Moly Studio — Moly OS Hardware Workbench',
      sysTag: 'Studio',
      'brand.sub': 'Cross-Arch Preemptive IoT OS Workbench (RV32 / RV64 / ARM Cortex-M)',
      'sidebar.toggle': 'Toggle Sidebar (Ctrl+B)',
      'sidebar.collapse': 'Collapse Sidebar (Ctrl+B)',
      'sidebar.expand': 'Expand Sidebar (Ctrl+B)',
      'top.buildWsl': 'Build (WSL2)',
      'top.building': 'Building...',
      'top.buildWslTitle': 'Rebuild kernel firmware in WSL2 (run.sh --build-only)',
      'top.qemuStart': 'Start QEMU',
      'top.qemuStop': 'Stop QEMU',
      'top.qemuTitle': 'Start or stop local WSL2 Espressif QEMU emulator',
      'conn.title': '1. Device Connection',
      'conn.tabSerial': 'Hardware COM',
      'conn.tabTcp': 'Local QEMU',
      'conn.portLabel': 'Serial Port (Windows COM)',
      'conn.refreshPortsTitle': 'Rescan COM serial ports',
      'conn.portHintInit': 'Plug in XIAO ESP32-C3 via USB-C and click ↻ to scan',
      'conn.portNone': '(No serial ports detected)',
      'conn.portNoneHint': 'No USB serial device found — plug in XIAO ESP32-C3 and click ↻',
      'conn.portChoose': 'Select a COM port to connect or flash',
      'conn.portScanErr': 'Port scan error: {err}',
      'conn.baudLabel': 'Baud Rate',
      'conn.baudDefault': '115200 (default)',
      'conn.autoReconnect': 'Auto-reconnect',
      'conn.autoReconnectTitle': 'Automatically wait and reconnect serial when board reboots',
      'conn.connect': 'Connect',
      'conn.disconnect': 'Disconnect',
      'conn.hwReset': 'HW Reset',
      'conn.hwResetTitle': 'Trigger hardware reset via RTS pulse',
      'conn.hostLabel': 'Host',
      'conn.tcpPortLabel': 'Port',
      'conn.disconnected': 'Disconnected',
      'conn.connectedSerial': 'Connected {target} @ {baud}',
      'conn.connectedQemu': 'Connected QEMU {target}',
      'qemu.boardLabel': 'Target Architecture / QEMU Board',
      'qemu.stoppedHint': 'QEMU Emulator: Stopped',
      'qemu.runningHint': 'QEMU Emulator: Running 127.0.0.1:{port} (PID {pid})',
      'qemu.startAndConnect': 'Start & Connect QEMU',
      'qemu.connectOnly': 'Connect',
      'flash.title': '2. Kernel Firmware Flash',
      'flash.fwLabel': 'Kernel image (for user apps, use MolyFS Upload below)',
      'flash.fwNone': '(No firmware — click "Build (WSL2)" first)',
      'flash.fwNoneHint': 'Click "Build (WSL2)" in the top bar to generate build/moly-esp32c3-flash.bin',
      'flash.fwMeta': 'Size {kb} KiB | Updated {mod}',
      'flash.fwErr': 'Failed to list firmware: {err}',
      'flash.baudLabel': 'Flash Baud Rate',
      'flash.baudFast': '460800 (Fast, recommended)',
      'flash.baudSafe': '115200 (Safe fallback)',
      'flash.baudTurbo': '921600 (Turbo)',
      'flash.postConnect': 'Auto-connect after flash',
      'flash.erase': 'Erase all',
      'flash.eraseTitle': 'Erase entire Flash before writing (clears KV and MolyFS files)',
      'flash.btn': '⚡ Flash to ESP32-C3',
      'flash.done': '✓ Done',
      'flash.fail': '✕ Failed',
      'flash.logOk': '[Flash] Success: {msg}',
      'flash.logFail': '[Flash] Failed: {msg}',
      'flash.noPort': '[Flash] Error: No COM port selected. Plug in XIAO ESP32-C3 and click ↻.',
      'flash.noFw': '[Flash] Error: No firmware selected.',
      'flash.wsErr': '[Flash] WebSocket connection error.',
      'gh.title': '3. GitHub Updates',
      'gh.unchecked': 'Unchecked',
      'gh.checking': 'Checking...',
      'gh.failed': 'Failed',
      'gh.connected': 'Connected',
      'gh.netErr': 'Network Error',
      'gh.updateAvail': 'Update {tag}',
      'gh.upToDate': 'Latest {tag}',
      'gh.repoLabel': 'GitHub Repo (owner/repo)',
      'gh.check': 'Check',
      'gh.intro': 'Click <b>Check</b> to fetch the latest GitHub Release and download official <code>.bin</code> firmware directly.',
      'gh.querying': 'Querying GitHub repository {repo}...',
      'gh.connectedNoRel': 'Connected to <b>{repo}</b> (local: <code>{local}</code>)',
      'gh.verLine': '<b>{name}</b> (remote <code>{tag}</code> / local <code>{local}</code>)',
      'gh.noBin': 'No .bin firmware asset attached to this release.',
      'gh.dlBtn': 'Download',
      'gh.dlIng': 'Downloading...',
      'gh.dlOk': 'Downloaded',
      'gh.dlFail': 'Failed',
      'gh.dlErr': 'Error',
      'gh.reqErr': 'Request error: {err}',
      'log.title': 'Build / Flash Log',
      'log.ready': 'Ready. Kernel build and flash progress logs will appear here.',
      'common.refresh': 'Refresh',
      'common.clear': 'Clear',
      'split.sidebar': 'Drag to resize sidebar (double-click to reset)',
      'split.vertical': 'Drag vertically to resize terminal & editor (double-click to reset)',
      'split.explorer': 'Drag horizontally to resize explorer width (double-click to reset)',
      'term.quickCmds': 'Quick cmds:',
      'term.ctrlCTitle': 'Send Ctrl+C (0x03) to abort running foreground loop',
      'term.autoScroll': 'Auto-scroll',
      'term.clear': 'Clear',
      'term.exportLog': 'Export Log',
      'term.modeText': 'Text',
      'term.cmdPlaceholder': 'Type command or paste multi-line snippet (auto-paced line by line), Enter to send, ↑/↓ history...',
      'term.send': 'Send',
      'fs.tabFiles': 'Files',
      'fs.tabTasks': 'Tasks',
      'iot.tabWireless': 'Wireless',
      'iot.tabTelemetry': 'Chart',
      'iot.tabCluster': 'Cluster',
      'iot.clusterStart': 'Start 3-ISA Bus',
      'iot.clusterStop': 'Stop',
      'iot.wifiScan': 'Scan',
      'iot.ntpSync': 'NTP Sync',
      'iot.wifiOff': 'Off',
      'iot.saveKv': 'Save KV',
      'iot.wifiConnectKv': 'Use KV',
      'iot.wifiConnect': 'Connect',
      'iot.bleScan': 'BLE Scan',
      'iot.bleHint': 'Click BLE Scan to discover nearby advertisements',
      'iot.bleAdvStart': 'Beacon',
      'iot.bleAdvStop': 'Stop',
      'iot.mqttConnect': 'Connect',
      'iot.mqttClose': 'Close',
      'iot.mqttPub': 'Pub',
      'iot.mqttSub': 'Sub',
      'iot.mqttRecv': 'Recv',
      'iot.teleWaiting': 'Listening for JSONL events...',
      'iot.telePause': 'Pause',
      'ed.lanOta': '📡 LAN OTA',
      'ed.lanOtaTitle': 'Push wirelessly over local LAN HTTP via fs fetch (cable-free updates)',
      'tpl.wifi_dht20_bucket': 'wifi_dht20_bucket.moly (Wi-Fi + NTP + Cloud CSV Upload)',
      'tpl.mqtt_cloud_control': 'mqtt_cloud_control.moly (MQTT Bidirectional LED/Servo Control)',
      'tpl.ble_wifi_batch': 'ble_wifi_batch.moly (Time-Sliced BLE RSSI -> MolyFS -> Wi-Fi Batch)',
      'tpl.rust_hello_mapp': '🦀 hello.rs (Standard Rust -> Cross-ISA Wasm32 .mapp)',
      'tpl.rust_sensor_mapp': '🦀 dht20_rust.rs (Standard Rust I2C DHT20 Telemetry .mapp)',
      'tpl.rust_mesh_mapp': '🦀 mesh_node.rs (Standard Rust Cross-Chip Self-Organizing .mapp)',
      'tpl.rust_field_mapp': '🦀 field_node.rs (Standard Rust Offline Spool + HTTPS TLS 1.3 .mapp)',
      'ed.compileMapp': '🦀 Build & Run .mapp',
      'ed.compileMappTitle': 'Compile standard Rust via local/WSL2 cargo into a sandboxed cross-ISA .mapp and run immediately',
      'fs.newBtn': '+ New',
      'fs.newTitle': 'Create new empty .moly file',
      'fs.refreshTitle': 'Sync board files and running tasks',
      'fs.clickToEdit': 'Click file to edit',
      'fs.usage': '{used}/{max} files · {kb} KiB',
      'fs.emptyDisconnected': 'Connect device then click ↻ to browse onboard Flash files',
      'fs.emptyBoard': 'No files in onboard Flash<br/>Write code on the right and click "⬆ Upload"',
      'fs.badgeRun': 'RUN',
      'fs.badgePaused': 'PAUSE',
      'fs.badgeKernel': 'SYS',
      'fs.btnAuto': 'AUTO',
      'fs.autoOnTitle': 'Boot autorun ON (click to disable)',
      'fs.autoOffTitle': 'Click to enable boot autorun',
      'fs.runTitle': 'Run {name} concurrently in background',
      'fs.pauseTitle': 'Pause {name}',
      'fs.resumeTitle': 'Resume {name}',
      'fs.stopTitle': 'Stop running {name}',
      'fs.delTitle': 'Delete {name} from Flash',
      'tasks.summaryIdle': 'Live Task Control',
      'tasks.summary': '{user} user · {total} total',
      'tasks.stopAll': '■ Stop All',
      'tasks.stopAllTitle': 'Stop all user tasks (kernel tasks stay protected)',
      'tasks.emptyDisconnected': 'Connect device to inspect running tasks',
      'tasks.emptyNone': 'No tasks found',
      'tasks.stack': 'Stack',
      'tasks.pauseId': 'Pause task #{id}',
      'tasks.resumeId': 'Resume task #{id}',
      'tasks.killId': 'Stop & destroy task #{id}',
      'ed.filePlaceholder': 'Filename, e.g. app.moly',
      'ed.autorun': 'Autorun',
      'ed.autorunTitle': 'Auto-launch concurrently in background on boot',
      'ed.upload': '⬆ Upload',
      'ed.uploadTitle': 'Write to onboard Flash (no kernel re-flash)',
      'ed.uploadRun': '▶ Upload & Run',
      'ed.uploadRunTitle': 'Write to Flash and launch concurrently',
      'ed.export': 'Export',
      'ed.exportTitle': 'Save local .moly file to PC',
      'ed.tempRun': 'Temp Run',
      'ed.tempRunTitle': 'Stream directly into repl> without writing Flash',
      'ed.codePlaceholder': '// Write .moly program (fn / bitwise / hex::byte / try-catch / fs / gpio / pwm / i2c / adc)...',
      'tpl.choose': '— Load .moly template —',
      'tpl.full_house': 'full_house.moly (All 8 Peripherals Combo)',
      'tpl.led_blink': 'led_blink.moly (Red/Green/Yellow LEDs)',
      'tpl.ir_servo': 'ir_servo.moly (IR Distance -> Servo D0->D3)',
      'tpl.dht20_monitor': 'dht20_monitor.moly (DHT20 Temp/Hum Monitor)',
      'tpl.dht20_logger': 'dht20_logger.moly (Fault-Tolerant CSV Logger)',
      'tpl.servo_sweep': 'servo_sweep.moly (SG90 Servo Sweep D3)',
      'tpl.smart_room': 'smart_room.moly (3-in-1 Smart Room Demo)',
      'msg.needConnect': 'Please connect a COM port or local QEMU first.',
      'msg.needPort': 'Please plug in the board and select a COM port first.',
      'msg.needFileName': 'Please enter a filename first (e.g. full_house.moly).',
      'msg.pastedLines': 'Multi-line paste detected: streaming {n} lines in order...',
      'msg.downloaded': 'Loaded {name} from Flash ({size} B, CRC32={crc})',
      'msg.stoppedAll': 'Stopped all {n} user task(s)',
      'msg.noUserTasks': 'No user tasks currently running',
      'msg.errGeneric': 'Error: {err}',
      'msg.qemuStarting': '[QEMU] Starting WSL2 Espressif QEMU (TCP 127.0.0.1:{port})...',
      'msg.qemuReady': '[QEMU] Ready on 127.0.0.1:{port} (PID {pid})',
      'msg.qemuFail': '[QEMU] Failed to start, WSL2 output:\n{logs}',
      'msg.qemuStopped': '[QEMU] Emulator stopped.',
      'msg.buildOk': '[Build] {msg}',
      'msg.buildErr': '[Build] Error: {msg}',
      'msg.ghSaved': '[GitHub] Saved firmware {name} ({size} B)',
    },
  };

  let currentLang = 'zh';
  try {
    const savedLang = localStorage.getItem('moly_studio_lang');
    if (savedLang && I18N[savedLang]) currentLang = savedLang;
  } catch (_) {}

  function t(key, vars = null) {
    const dict = I18N[currentLang] || I18N.zh;
    let s = dict[key] ?? I18N.zh[key] ?? key;
    if (vars) {
      for (const [k, v] of Object.entries(vars)) {
        s = s.replaceAll(`{${k}}`, String(v));
      }
    }
    return s;
  }

  // --- 全局状态 ---
  let wsTerm = null;
  let connState = { connected: false, mode: 'idle', target: '', baud: 115200 };
  let qemuState = { running: false, port: 4320, pid: null };
  let flashState = { status: 'idle', percent: 0 }; // 'idle' | 'flashing' | 'ok' | 'fail'
  let cmdHistory = [];
  let histIdx = -1;
  let rawLogBuffer = '';
  let activeFileName = 'full_house.moly';
  let cachedFiles = [];
  let cachedStats = { used_slots: 0, max_slots: 32, used_bytes: 0 };
  let cachedTasks = [];
  let cachedPorts = [];
  let cachedFirmware = [];
  let activeExplorerTab = 'files'; // 'files' | 'tasks'
  let inRepl = false;
  let taskLogPristine = true;

  // ANSI 彩色解析状态
  let ansiBold = false;
  let ansiFg = '';
  let ansiPartial = '';

  // --- 纯英文内置 .moly 模板（遵循「Moly OS 内核与示例输出全英文」规范，已同步 D3/GPIO5 舵机新接线） ---
  const TEMPLATES = {
    full_house: {
      name: 'full_house.moly',
      autorun: false,
      code: [
        '// XIAO ESP32-C3 Full 8-Peripheral Interactive Demo (single non-blocking task)',
        '// D0=IR(GPIO2)  D1=Knob(GPIO3)  D2=YellowLED(GPIO4)  D3=Servo(GPIO5)',
        '// D4/D5=DHT20(GPIO6/7)  D8=RedLED(GPIO8)  D9=Button(GPIO9)  D10=GreenLED(GPIO10)',
        'fn clamp(v, lo, hi) {',
        '    if v < lo { return lo }',
        '    if v > hi { return hi }',
        '    return v',
        '}',
        '',
        'gpio::mode(4, out)',
        'gpio::mode(8, out)',
        'gpio::mode(10, out)',
        'gpio::mode(9, pu)',
        'pwm::setup(0, 5, 50)',
        'i2c::on(6, 7, 100000)',
        '',
        'if !fs::exists("temp_log.csv") {',
        '    fs::write("temp_log.csv", "uptime_s,temp_c,hum_pct\\n")',
        '}',
        '',
        'let mode = 0 // 0=Knob(Green LED), 1=IR(Yellow LED)',
        'gpio::set(10, 1)',
        'gpio::set(4, 0)',
        'print("[mode] Knob -> Servo (press D9 button to toggle IR mode)")',
        '',
        'let last_btn = 1',
        'let smooth = adc::read_mv(3)',
        'let last_deg = 999',
        'let tick = 0',
        'let dht_stage = 0',
        'let dht_ts = time::now_ms()',
        '',
        'loop {',
        '    let now = time::now_ms()',
        '    let btn = gpio::get(9)',
        '    if btn == 0 && last_btn == 1 {',
        '        mode = 1 - mode',
        '        if mode == 0 {',
        '            gpio::set(10, 1)',
        '            gpio::set(4, 0)',
        '            smooth = adc::read_mv(3)',
        '            print("[mode] Knob -> Servo (D1 -> D3)")',
        '        } else {',
        '            gpio::set(10, 0)',
        '            gpio::set(4, 1)',
        '            smooth = adc::read_mv(2)',
        '            print("[mode] IR -> Servo (D0 -> D3)")',
        '        }',
        '    }',
        '    last_btn = btn',
        '',
        '    let mv = 0',
        '    if mode == 0 { mv = adc::read_mv(3) } else { mv = adc::read_mv(2) }',
        '    smooth = (smooth * 3 + mv) / 4',
        '    let deg = clamp((smooth * 180) / 3100, 0, 180)',
        '    let diff = deg - last_deg',
        '    if diff < 0 { diff = -diff }',
        '    if last_deg == 999 || diff >= 2 {',
        '        pwm::servo(0, deg)',
        '        last_deg = deg',
        '    }',
        '',
        '    tick = tick + 1',
        '    if tick % 15 == 0 { gpio::toggle(8) }',
        '',
        '    if dht_stage == 0 && now - dht_ts >= 5000 {',
        '        try {',
        '            i2c::write(0x38, "AC 33 00")',
        '            dht_stage = 1',
        '            dht_ts = now',
        '        } catch err { dht_ts = now }',
        '    } else if dht_stage == 1 && now - dht_ts >= 120 {',
        '        try {',
        '            let raw = i2c::read(0x38, 7)',
        '            let b1 = hex::byte(raw, 1)',
        '            let b2 = hex::byte(raw, 2)',
        '            let b3 = hex::byte(raw, 3)',
        '            let b4 = hex::byte(raw, 4)',
        '            let b5 = hex::byte(raw, 5)',
        '            let s_rh = (b1 << 12) | (b2 << 4) | (b3 >> 4)',
        '            let s_t  = ((b3 & 0x0F) << 16) | (b4 << 8) | b5',
        '            let rh10 = (s_rh * 1000) / 1048576',
        '            let t10  = (s_t * 2000) / 1048576 - 500',
        '            let t_str = str(t10 / 10) + "." + str(t10 % 10)',
        '            let h_str = str(rh10 / 10) + "." + str(rh10 % 10)',
        '            fs::append("temp_log.csv", str(now / 1000) + "," + t_str + "," + h_str + "\\n")',
        '            print("[DHT20]", t_str + "C |", h_str + "%RH | deg=" + str(last_deg))',
        '        } catch err {',
        '            print("[DHT20 warn]", err)',
        '        }',
        '        dht_stage = 0',
        '        dht_ts = now',
        '    }',
        '    time::sleep(30)',
        '}',
      ].join('\n'),
    },

    led_blink: {
      name: 'led_blink.moly',
      autorun: true,
      code: [
        '// XIAO ESP32-C3 Red (D8/GPIO8) + Green (D10/GPIO10) + Yellow (D2/GPIO4) chase',
        'gpio::mode(8, out)',
        'gpio::mode(10, out)',
        'gpio::mode(4, out)',
        'let tick = 0',
        'loop {',
        '    gpio::toggle(10)',
        '    if tick % 2 == 0 { gpio::toggle(4) }',
        '    if tick % 3 == 0 { gpio::toggle(8) }',
        '    tick = tick + 1',
        '    time::sleep(160)',
        '}',
      ].join('\n'),
    },

    ir_servo: {
      name: 'ir_servo.moly',
      autorun: false,
      code: [
        '// Waveshare 9523 IR (D0/GPIO2) -> SG90 Servo (D3/GPIO5) with smoothing & 2-deg deadband',
        'fn clamp(v, lo, hi) {',
        '    if v < lo { return lo }',
        '    if v > hi { return hi }',
        '    return v',
        '}',
        '',
        'pwm::setup(0, 5, 50)',
        'let smooth = adc::read_mv(2)',
        'let last_deg = 999',
        'loop {',
        '    let mv = adc::read_mv(2)',
        '    smooth = (smooth * 3 + mv) / 4',
        '    let deg = clamp((smooth * 180) / 3100, 0, 180)',
        '    let diff = deg - last_deg',
        '    if diff < 0 { diff = -diff }',
        '    if last_deg == 999 || diff >= 2 {',
        '        pwm::servo(0, deg)',
        '        last_deg = deg',
        '    }',
        '    time::sleep(40)',
        '}',
      ].join('\n'),
    },

    dht20_monitor: {
      name: 'dht20_monitor.moly',
      autorun: false,
      code: [
        '// KP-DHT20 (I2C 0x38, D4=GPIO6 SDA, D5=GPIO7 SCL) live temperature & humidity',
        'fn sample_dht20() {',
        '    i2c::write(0x38, "AC 33 00")',
        '    time::sleep(100)',
        '    let raw = i2c::read(0x38, 7)',
        '    let b1 = hex::byte(raw, 1)',
        '    let b2 = hex::byte(raw, 2)',
        '    let b3 = hex::byte(raw, 3)',
        '    let b4 = hex::byte(raw, 4)',
        '    let b5 = hex::byte(raw, 5)',
        '    let s_rh = (b1 << 12) | (b2 << 4) | (b3 >> 4)',
        '    let s_t  = ((b3 & 0x0F) << 16) | (b4 << 8) | b5',
        '    let rh10 = (s_rh * 1000) / 1048576',
        '    let t10  = (s_t * 2000) / 1048576 - 500',
        '    print("[DHT20]", str(t10 / 10) + "." + str(t10 % 10) + "C |", str(rh10 / 10) + "." + str(rh10 % 10) + "%RH")',
        '}',
        '',
        'i2c::on(6, 7, 100000)',
        'loop {',
        '    sample_dht20()',
        '    time::sleep(2000)',
        '}',
      ].join('\n'),
    },

    dht20_logger: {
      name: 'dht20_logger.moly',
      autorun: false,
      code: [
        '// KP-DHT20 fault-tolerant CSV logger (try/catch + MolyFS fs::append)',
        'if !fs::exists("temp_log.csv") {',
        '    fs::write("temp_log.csv", "uptime_s,temp_c,hum_pct\\n")',
        '}',
        'i2c::on(6, 7, 100000)',
        'loop {',
        '    try {',
        '        i2c::write(0x38, "AC 33 00")',
        '        time::sleep(100)',
        '        let raw = i2c::read(0x38, 7)',
        '        let b1 = hex::byte(raw, 1)',
        '        let b2 = hex::byte(raw, 2)',
        '        let b3 = hex::byte(raw, 3)',
        '        let b4 = hex::byte(raw, 4)',
        '        let b5 = hex::byte(raw, 5)',
        '        let s_rh = (b1 << 12) | (b2 << 4) | (b3 >> 4)',
        '        let s_t  = ((b3 & 0x0F) << 16) | (b4 << 8) | b5',
        '        let rh10 = (s_rh * 1000) / 1048576',
        '        let t10  = (s_t * 2000) / 1048576 - 500',
        '        let row = str(time::now_ms() / 1000) + "," + str(t10 / 10) + "." + str(t10 % 10) + "," + str(rh10 / 10) + "." + str(rh10 % 10) + "\\n"',
        '        fs::append("temp_log.csv", row)',
        '        print("[log]", row)',
        '    } catch err {',
        '        print("[log warn] sensor retry:", err)',
        '    }',
        '    time::sleep(5000)',
        '}',
      ].join('\n'),
    },

    servo_sweep: {
      name: 'servo_sweep.moly',
      autorun: false,
      code: [
        '// TowerPro SG90 smooth sweep (D3/GPIO5, 50 Hz PWM)',
        'pwm::setup(0, 5, 50)',
        'loop {',
        '    for step in 0..7 {',
        '        pwm::servo(0, step * 30)',
        '        time::sleep(250)',
        '    }',
        '    for step in 0..7 {',
        '        pwm::servo(0, 180 - step * 30)',
        '        time::sleep(250)',
        '    }',
        '}',
      ].join('\n'),
    },

    smart_room: {
      name: 'smart_room.moly',
      autorun: false,
      code: [
        '// 3-in-1 Demo: Green LED (D10) + IR->Servo (D0->D3) + DHT20 Temp (D4/D5)',
        'gpio::mode(10, out)',
        'pwm::setup(0, 5, 50)',
        'i2c::on(6, 7, 100000)',
        'let smooth = adc::read_mv(2)',
        'let tick = 0',
        'loop {',
        '    let mv = adc::read_mv(2)',
        '    smooth = (smooth * 3 + mv) / 4',
        '    let deg = (smooth * 180) / 3100',
        '    if deg < 0 { deg = 0 }',
        '    if deg > 180 { deg = 180 }',
        '    pwm::servo(0, deg)',
        '    if tick % 10 == 0 { gpio::toggle(10) }',
        '    if tick % 60 == 0 {',
        '        i2c::write(0x38, "AC 33 00")',
        '        time::sleep(90)',
        '        let raw = i2c::read(0x38, 7)',
        '        let b3 = hex::byte(raw, 3)',
        '        let b4 = hex::byte(raw, 4)',
        '        let b5 = hex::byte(raw, 5)',
        '        let s_t = ((b3 & 0x0F) << 16) | (b4 << 8) | b5',
        '        let t10 = (s_t * 2000) / 1048576 - 500',
        '        print("[room]", str(t10 / 10) + "." + str(t10 % 10) + "C | IR=" + str(mv) + "mV | deg=" + str(deg))',
        '    }',
        '    tick = tick + 1',
        '    time::sleep(50)',
        '}',
      ].join('\n'),
    },

    wifi_dht20_bucket: {
      name: 'wifi_dht20_bucket.moly',
      autorun: false,
      code: [
        '// Wi-Fi + NTP + KP-DHT20 (D4/D5) -> MolyFS CSV -> Cloud HTTP Bucket Upload',
        '// Tip: save Wi-Fi credentials first via `kv set wifi_ssid <SSID>` & `kv set wifi_pass <PASS>`',
        'let ssid = kv::get("wifi_ssid")',
        'let pass = kv::get("wifi_pass")',
        'let url  = "http://YOUR_SERVER_IP/moly-bucket/moly-iot/dht20.csv?token=YOUR_TOKEN"',
        '',
        'wifi::connect(ssid, pass)',
        'time::sync("pool.ntp.org")',
        'i2c::on(6, 7, 100000)',
        'fs::write("dht20_upload.csv", "epoch_s,temp_c,rh_pct\\n")',
        '',
        'for i in 0..3 {',
        '    i2c::write(0x38, "AC 33 00")',
        '    time::sleep(100)',
        '    let raw = i2c::read(0x38, 7)',
        '    let b1 = hex::byte(raw, 1); let b2 = hex::byte(raw, 2)',
        '    let b3 = hex::byte(raw, 3); let b4 = hex::byte(raw, 4); let b5 = hex::byte(raw, 5)',
        '    let s_rh = (b1 << 12) | (b2 << 4) | (b3 >> 4)',
        '    let s_t  = ((b3 & 0x0F) << 16) | (b4 << 8) | b5',
        '    let rh10 = (s_rh * 1000) / 1048576',
        '    let t10  = (s_t * 2000) / 1048576 - 500',
        '    let t_s  = str(t10 / 10) + "." + str(t10 % 10)',
        '    let h_s  = str(rh10 / 10) + "." + str(rh10 % 10)',
        '    evt::kv("dht20", "temp_c", t_s, "rh_pct", h_s)',
        '    fs::append("dht20_upload.csv", str(time::epoch()) + "," + t_s + "," + h_s + "\\n")',
        '    time::sleep(1500)',
        '}',
        '',
        'let csv = fs::read("dht20_upload.csv")',
        'let resp = net::http_post(url, csv)',
        'print("[cloud] HTTP", net::http_status(), resp)',
      ].join('\n'),
    },

    mqtt_cloud_control: {
      name: 'mqtt_cloud_control.moly',
      autorun: false,
      code: [
        '// MQTT 3.1.1 Bidirectional Cloud Control (JSON -> Yellow LED D2 + SG90 Servo D3)',
        '// Expects JSON command on topic `moly/xiao/cmd`: {"led":1,"servo":120}',
        'let broker = "YOUR_BROKER_IP"',
        'let user   = "YOUR_MQTT_USER"',
        'let pass   = "YOUR_MQTT_PASS"',
        '',
        'gpio::mode(4, out)',
        'pwm::setup(0, 5, 50)',
        'mqtt::connect(broker, 1883, "xiao-c3", user, pass)',
        'mqtt::sub("moly/xiao/cmd")',
        'mqtt::pub("moly/xiao/status", "{\\"online\\":true,\\"os\\":\\"MolyOS-1.0\\"}")',
        '',
        'loop {',
        '    let msg = mqtt::recv(5000)',
        '    if len(msg) > 0 {',
        '        print("[mqtt rx]", mqtt::last_topic(), "=>", msg)',
        '        if json::has(msg, "led") {',
        '            gpio::set(4, json::get(msg, "led"))',
        '        }',
        '        if json::has(msg, "servo") {',
        '            let deg = json::get(msg, "servo")',
        '            pwm::servo(0, deg)',
        '            evt::kv("servo", "deg", deg)',
        '        }',
        '        mqtt::pub("moly/xiao/ack", "{\\"ok\\":true}")',
        '    }',
        '}',
      ].join('\n'),
    },

    ble_wifi_batch: {
      name: 'ble_wifi_batch.moly',
      autorun: false,
      code: [
        '// Time-Sliced IoT Research Pattern (Single-Antenna 2.4 GHz Sharing):',
        '// 1) Sync SNTP time over saved KV Wi-Fi -> release Wi-Fi radio',
        '// 2) Run 3 rounds of BLE 5.0 RSSI scanning into power-loss-safe MolyFS CSV + light sleep',
        '// 3) Reconnect KV Wi-Fi and batch-report summary via MQTT/HTTP',
        'let rounds = 3',
        'wifi::connect()',
        'try { time::sync() } catch e { print("[ntp warn]", e) }',
        'wifi::off()',
        '',
        'fs::write("ble_rssi.csv", "epoch_s,mac,rssi,name\\n")',
        'let mut r = 0',
        'while r < rounds {',
        '    let csv = ble::scan_csv(3000)',
        '    if len(csv) > 0 { fs::append("ble_rssi.csv", csv) }',
        '    evt::kv("ble_batch", "round", r + 1, "bytes", fs::size("ble_rssi.csv"))',
        '    r += 1',
        '    if r < rounds { power::sleep(2000) }',
        '}',
        '',
        'wifi::connect()',
        'print("[batch] Ready to upload ble_rssi.csv:", fs::size("ble_rssi.csv"), "B | IP:", wifi::ip())',
      ].join('\n'),
    },

    rust_hello_mapp: {
      name: 'hello.rs',
      autorun: false,
      code: [
        '//! Standard `no_std` safe Rust `.mapp` — compiles ONCE and runs on',
        '//! ESP32-C3 (RV32), ARM Cortex-M3, QEMU RV32, and 64-bit SiFive U540!',
        '#![no_std]',
        '#![forbid(unsafe_code)]',
        '',
        'use moly_sdk::{evt, println, sys, time};',
        '',
        'moly_sdk::app!(main);',
        '',
        'fn fib(n: u32) -> u32 {',
        '    let (mut a, mut b) = (0u32, 1u32);',
        '    for _ in 0..n {',
        '        let next = a.wrapping_add(b);',
        '        a = b;',
        '        b = next;',
        '    }',
        '    a',
        '}',
        '',
        'fn main() -> i32 {',
        '    let f10 = fib(10);',
        '    let raw: f64 = 2500.0;',
        '    let deg = ((raw - 1340.0) * 180.0 / 1760.0) as i64;',
        '    println!("[rust-mapp] fib(10)={} deg={} rand=0x{:08x}", f10, deg, sys::rand_u32());',
        '    evt::kv_i64("rust_mapp", "fib10", f10 as i64);',
        '    time::sleep_ms(50);',
        '    42',
        '}',
      ].join('\n'),
    },

    rust_sensor_mapp: {
      name: 'dht20_rust.rs',
      autorun: false,
      code: [
        '//! Standard `no_std` safe Rust I2C DHT20 + Live Waveform Telemetry `.mapp`',
        '#![no_std]',
        '#![forbid(unsafe_code)]',
        '',
        'use moly_sdk::{evt, i2c, println, time};',
        '',
        'moly_sdk::app!(main);',
        '',
        'fn main() -> i32 {',
        '    if i2c::on(6, 7, 100_000).is_err() {',
        '        println!("[dht20-rust] I2C unsupported on this board");',
        '        return -1;',
        '    }',
        '    let mut raw = [0u8; 7];',
        '    while !time::is_cancelled() {',
        '        if i2c::write(0x38, &[0xAC, 0x33, 0x00]).is_ok() {',
        '            if time::sleep_ms(90) { break; }',
        '            if i2c::read(0x38, &mut raw).is_ok() {',
        '                let s_rh = ((raw[1] as u32) << 12) | ((raw[2] as u32) << 4) | ((raw[3] as u32) >> 4);',
        '                let s_t = (((raw[3] as u32) & 0x0F) << 16) | ((raw[4] as u32) << 8) | (raw[5] as u32);',
        '                let rh10 = ((s_rh as i64) * 1000) / 1_048_576;',
        '                let t10 = ((s_t as i64) * 2000) / 1_048_576 - 500;',
        '                evt::kv_i64("dht20_rs", "temp_x10", t10);',
        '                evt::kv_i64("dht20_rs", "rh_x10", rh10);',
        '                println!("[dht20-rust] {}.{} C | {}.{} %RH", t10 / 10, (t10 % 10).abs(), rh10 / 10, rh10 % 10);',
        '            }',
        '        }',
        '        if time::sleep_ms(1500) { break; }',
        '    }',
        '    0',
        '}',
      ].join('\n'),
    },

    rust_mesh_mapp: {
      name: 'mesh_node.rs',
      autorun: false,
      code: [
        '//! Cross-chip self-organizing `.mapp`: auto-detects board role (GATEWAY vs WORKER)',
        '#![no_std]',
        '#![forbid(unsafe_code)]',
        '',
        'use moly_sdk::{board, evt, ipc, println, uart1};',
        '',
        'moly_sdk::app!(main);',
        '',
        'fn main() -> i32 {',
        '    let mut nb = [0u8; 48];',
        '    let mut ab = [0u8; 32];',
        '    let bname = board::name(&mut nb);',
        '    let barch = board::arch(&mut ab);',
        '    let role = if board::has_cap(board::caps::WIFI) { "GATEWAY" } else { "WORKER" };',
        '    println!("[mesh] board=\'{}\' arch=\'{}\' caps=0x{:04X} role={}", bname, barch, board::caps(), role);',
        '    evt::kv_str("mesh_node", "role", role);',
        '    let _ = ipc::send("mesh", role);',
        '    let mut ib = [0u8; 32];',
        '    if let Ok(Some(n)) = ipc::recv("mesh", &mut ib, 200) {',
        '        println!("[mesh] ipc_echo={}", core::str::from_utf8(&ib[..n]).unwrap_or("?"));',
        '    }',
        '    if board::has_cap(board::caps::UART1) && uart1::on(115_200, None, None).is_ok() {',
        '        let _ = uart1::send(b"PING:MOLY\\r\\n");',
        '        let mut rx = [0u8; 64];',
        '        if let Ok(n) = uart1::recv(&mut rx, 400) {',
        '            if n > 0 { println!("[mesh] uart1_peer={}", core::str::from_utf8(&rx[..n]).unwrap_or("<bin>").trim()); }',
        '        }',
        '        uart1::off();',
        '    }',
        '    0',
        '}',
      ].join('\n'),
    },

    rust_field_mapp: {
      name: 'field_node.rs',
      autorun: false,
      code: [
        '//! Resilient Store-and-Forward IoT Field Node (Moly OS v1.4.0)',
        '//! Samples ADC -> spools to MolyFS v2 ring buffer -> wifi::ensure -> HTTPS TLS 1.3 flush',
        '#![no_std]',
        '#![forbid(unsafe_code)]',
        '',
        'use core::fmt::{self, Write};',
        'use moly_sdk::{adc, board, evt, kv, logbuf, println, sys, time, wireless};',
        '',
        'moly_sdk::app!(main);',
        '',
        'struct Buf<const N: usize> { b: [u8; N], n: usize }',
        'impl<const N: usize> Buf<N> {',
        '    const fn new() -> Self { Self { b: [0; N], n: 0 } }',
        '    fn as_str(&self) -> &str { core::str::from_utf8(&self.b[..self.n]).unwrap_or("") }',
        '}',
        'impl<const N: usize> Write for Buf<N> {',
        '    fn write_str(&mut self, s: &str) -> fmt::Result {',
        '        let k = s.len().min(N - self.n);',
        '        self.b[self.n..self.n + k].copy_from_slice(&s.as_bytes()[..k]);',
        '        self.n += k;',
        '        Ok(())',
        '    }',
        '}',
        '',
        'fn main() -> i32 {',
        '    let mut ab = [0u8; 32];',
        '    let arch = board::arch(&mut ab);',
        '    let mv = if board::has_cap(board::caps::ADC) { adc::read_mv(3).unwrap_or(0) as i32 } else { (sys::rand_u32() % 3300) as i32 };',
        '    let mut rec = Buf::<160>::new();',
        '    let _ = write!(rec, "{{\\"ts_ms\\":{},\\"arch\\":\\"{}\\",\\"mv\\":{}}}", time::now_ms(), arch, mv);',
        '    println!("[field] sampled: {}", rec.as_str());',
        '    evt::kv_i64("field_node", "mv", mv as i64);',
        '    if !board::has_cap(board::caps::FLASH_FS) { return 0; }',
        '    let pending = logbuf::push("field.log", rec.as_str(), 16_384).unwrap_or(0);',
        '    println!("[field] spooled -> field.log ({} pending)", pending);',
        '    let mut ub = [0u8; 128];',
        '    if let Ok(ulen) = kv::get("field_url", &mut ub) {',
        '        let url = core::str::from_utf8(&ub[..ulen]).unwrap_or("");',
        '        if !url.is_empty() && board::has_cap(board::caps::WIFI) && wireless::wifi_ensure(2).is_ok() {',
        '            let mut batch = [0u8; 1024];',
        '            if let Ok(blen) = logbuf::peek("field.log", 4, &mut batch) {',
        '                let body = core::str::from_utf8(&batch[..blen]).unwrap_or("");',
        '                let mut resp = [0u8; 256];',
        '                if let Ok(rlen) = wireless::http_post(url, body, &mut resp, 15_000) {',
        '                    let n = logbuf::pop("field.log", body.lines().count()).unwrap_or(0);',
        '                    println!("[field] HTTPS flush OK ({} B) -> popped {} record(s)", rlen, n);',
        '                }',
        '            }',
        '        }',
        '    }',
        '    0',
        '}',
      ].join('\n'),
    },
  };

  // --- 应用语言切换（实时全页面刷新，无需重载） ---
  function applyLanguage(lang) {
    if (!I18N[lang]) return;
    currentLang = lang;
    try {
      localStorage.setItem('moly_studio_lang', lang);
    } catch (_) {}

    document.documentElement.lang = t('htmlLang');
    document.title = t('pageTitle');

    document.querySelectorAll('#langSwitch .seg-btn').forEach((b) => {
      b.classList.toggle('active', b.dataset.lang === lang);
    });

    document.querySelectorAll('[data-i18n]').forEach((el) => {
      const k = el.getAttribute('data-i18n');
      if (el.id === 'taskLog' && !taskLogPristine) return;
      el.textContent = t(k);
    });
    document.querySelectorAll('[data-i18n-html]').forEach((el) => {
      if (el.id === 'ghResult' && $('ghBadge').dataset.checked === '1') return;
      el.innerHTML = t(el.getAttribute('data-i18n-html'));
    });
    document.querySelectorAll('[data-i18n-title]').forEach((el) => {
      el.title = t(el.getAttribute('data-i18n-title'));
    });
    document.querySelectorAll('[data-i18n-placeholder]').forEach((el) => {
      el.placeholder = t(el.getAttribute('data-i18n-placeholder'));
    });

    // 同步动态 UI 组件文字
    updateConnectionUi();
    updateQemuUi(qemuState);
    renderFlashProgress();
    renderPortsDropdown();
    renderFirmwareDropdown();
    renderFsUsageAndList();
    renderTaskSummaryAndList();
    updateSidebarToggleTitle();
  }

  document.querySelectorAll('#langSwitch .seg-btn').forEach((btn) => {
    btn.onclick = () => applyLanguage(btn.dataset.lang);
  });

  // --- 终端渲染 ---
  const termEl = $('terminal');

  function scrollToBottom() {
    if ($('chkAutoScroll').checked) {
      termEl.scrollTop = termEl.scrollHeight;
    }
  }

  function appendSysLine(msg, cls = 'term-sys') {
    const tag = `[${t('sysTag')}]`;
    const div = document.createElement('div');
    div.className = cls;
    div.textContent = `${tag} ${msg}`;
    termEl.appendChild(div);
    rawLogBuffer += `${tag} ${msg}\n`;
    trimTerminal();
    scrollToBottom();
  }

  function trimTerminal() {
    while (termEl.childNodes.length > 2500) {
      termEl.removeChild(termEl.firstChild);
    }
  }

  function appendSpan(text) {
    if (!text) return;
    const span = document.createElement('span');
    let cls = [];
    if (ansiBold) cls.push('ansi-bold');
    if (ansiFg) cls.push(ansiFg);
    if (cls.length) span.className = cls.join(' ');
    span.textContent = text;
    termEl.appendChild(span);
  }

  function appendAnsiText(chunk) {
    rawLogBuffer += chunk;
    if (rawLogBuffer.length > 200000) {
      rawLogBuffer = rawLogBuffer.slice(-150000);
    }

    let text = ansiPartial + chunk.replace(/\r\n/g, '\n');
    ansiPartial = '';

    const escIdx = text.lastIndexOf('\x1b');
    if (escIdx !== -1 && escIdx > text.length - 16) {
      const tail = text.slice(escIdx);
      if (!/^\x1b\[[0-9;?]*[A-Za-z]/.test(tail)) {
        ansiPartial = tail;
        text = text.slice(0, escIdx);
      }
    }

    const csiRe = /\x1b\[([0-9;]*)([A-Za-z])/g;
    let last = 0;
    let m;
    while ((m = csiRe.exec(text)) !== null) {
      if (m.index > last) {
        appendSpan(text.slice(last, m.index).replace(/\r/g, ''));
      }
      const params = m[1];
      const cmd = m[2];
      if (cmd === 'm') {
        const codes = params === '' ? [0] : params.split(';').map((x) => parseInt(x, 10) || 0);
        for (const c of codes) {
          if (c === 0) {
            ansiBold = false;
            ansiFg = '';
          } else if (c === 1) {
            ansiBold = true;
          } else if ((c >= 30 && c <= 37) || (c >= 90 && c <= 97)) {
            ansiFg = `ansi-${c}`;
          }
        }
      } else if (cmd === 'J' && params === '2') {
        termEl.innerHTML = '';
      }
      last = csiRe.lastIndex;
    }

    if (last < text.length) {
      appendSpan(text.slice(last).replace(/\r/g, ''));
    }

    trimTerminal();
    scrollToBottom();
  }

  function appendTaskLog(line) {
    const el = $('taskLog');
    if (taskLogPristine) {
      el.textContent = '';
      taskLogPristine = false;
    }
    el.textContent += line + '\n';
    el.scrollTop = el.scrollHeight;
  }

  // --- 烧录进度条状态渲染（完成后由 100% 切换为「✓ 已成功 / ✓ 完了 / ✓ Done」） ---
  function renderFlashProgress() {
    const pWrap = $('flashProgressWrap');
    const pFill = $('flashProgressFill');
    const pTxt = $('flashProgressText');
    if (flashState.status === 'idle') {
      pWrap.classList.add('hidden');
      return;
    }
    pWrap.classList.remove('hidden');
    pFill.classList.toggle('ok', flashState.status === 'ok');
    pFill.classList.toggle('fail', flashState.status === 'fail');
    pTxt.classList.toggle('ok', flashState.status === 'ok');
    pTxt.classList.toggle('fail', flashState.status === 'fail');

    if (flashState.status === 'ok') {
      pFill.style.width = '100%';
      pTxt.textContent = t('flash.done');
    } else if (flashState.status === 'fail') {
      pTxt.textContent = t('flash.fail');
    } else {
      const pct = Math.max(0, Math.min(99, flashState.percent));
      pFill.style.width = `${pct}%`;
      pTxt.textContent = `${pct}%`;
    }
  }

  // --- WebSocket 终端桥接 ---
  function initTerminalWs() {
    const proto = location.protocol === 'https:' ? 'wss' : 'ws';
    wsTerm = new WebSocket(`${proto}://${location.host}/ws/terminal`);

    let rxExitTail = '';
    let taskRefreshTimer = null;

    wsTerm.onmessage = (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.type === 'rx') {
        const plain = (msg.text || '').replace(/\x1b\[[0-9;?]*[A-Za-z]/g, '');
        if (plain.includes('repl>') || plain.includes('...>')) {
          inRepl = true;
        } else if (plain.includes('moly>')) {
          inRepl = false;
        }
        rxExitTail = (rxExitTail + plain).slice(-96);
        if (
          connState.connected &&
          (rxExitTail.includes('Exited (') || rxExitTail.includes('Trapped:'))
        ) {
          rxExitTail = '';
          if (taskRefreshTimer) clearTimeout(taskRefreshTimer);
          taskRefreshTimer = setTimeout(() => {
            taskRefreshTimer = null;
            if (connState.connected && !inRepl) refreshTasks(true);
          }, 260);
        }
        if (window.MolyStudio && window.MolyStudio.onRxPlain) {
          window.MolyStudio.onRxPlain(plain);
        }
        if ($('chkHexView').checked) {
          const span = document.createElement('span');
          span.className = 'term-hex';
          span.textContent = msg.hex + ' ';
          termEl.appendChild(span);
          scrollToBottom();
        } else {
          appendAnsiText(msg.text);
        }
      } else if (msg.type === 'status') {
        const wasConnected = connState.connected;
        connState = msg;
        if (!msg.connected) {
          inRepl = false;
        }
        updateConnectionUi();
        if (msg.msg && msg.msg !== '就绪' && msg.msg !== 'Ready') {
          appendSysLine(msg.msg, msg.connected ? 'term-sys' : 'term-warn');
        }
        if (msg.connected && !wasConnected) {
          setTimeout(() => refreshFilesAndTasks(true), 600);
          if (window.MolyStudio && window.MolyStudio.onConnected) {
            window.MolyStudio.onConnected();
          }
        } else if (!msg.connected && wasConnected) {
          if (window.MolyStudio && window.MolyStudio.onDisconnected) {
            window.MolyStudio.onDisconnected();
          }
        }
      } else if (msg.type === 'sys') {
        appendSysLine(msg.msg, msg.level === 'warn' ? 'term-warn' : 'term-sys');
      }
    };

    wsTerm.onclose = () => {
      connState.connected = false;
      updateConnectionUi();
      setTimeout(initTerminalWs, 1500);
    };
  }

  function wsSend(obj) {
    if (wsTerm && wsTerm.readyState === WebSocket.OPEN) {
      wsTerm.send(JSON.stringify(obj));
    }
  }

  function updateConnectionUi() {
    const pill = $('connPill');
    const txt = $('connPillText');
    const btnCom = $('btnConnectSerial');
    const btnTcp = $('btnConnectTcp');
    const btnReset = $('btnHwReset');

    if (connState.connected) {
      pill.classList.remove('disconnected');
      pill.classList.add('connected');
      txt.textContent =
        connState.mode === 'serial'
          ? t('conn.connectedSerial', { target: connState.target, baud: connState.baud })
          : t('conn.connectedQemu', { target: connState.target });
      btnCom.textContent = connState.mode === 'serial' ? t('conn.disconnect') : t('conn.connect');
      btnTcp.textContent = connState.mode === 'tcp' ? t('conn.disconnect') : t('qemu.connectOnly');
      btnReset.disabled = connState.mode !== 'serial';
    } else {
      pill.classList.remove('connected');
      pill.classList.add('disconnected');
      txt.textContent = t('conn.disconnected');
      btnCom.textContent = t('conn.connect');
      btnTcp.textContent = t('qemu.connectOnly');
      btnReset.disabled = true;
    }
  }

  // --- MolyFS 板载文件 + 实时任务 + 无线面板 + 实时遥测图表 ---
  function setExplorerTab(tab) {
    activeExplorerTab = tab;
    $('tabFiles').classList.toggle('active', tab === 'files');
    $('tabTasks').classList.toggle('active', tab === 'tasks');
    if ($('tabWireless')) $('tabWireless').classList.toggle('active', tab === 'wireless');
    if ($('tabTelemetry')) $('tabTelemetry').classList.toggle('active', tab === 'telemetry');
    if ($('tabCluster')) $('tabCluster').classList.toggle('active', tab === 'cluster');
    $('viewFiles').classList.toggle('hidden', tab !== 'files');
    $('viewTasks').classList.toggle('hidden', tab !== 'tasks');
    if ($('viewWireless')) $('viewWireless').classList.toggle('hidden', tab !== 'wireless');
    if ($('viewTelemetry')) $('viewTelemetry').classList.toggle('hidden', tab !== 'telemetry');
    if ($('viewCluster')) $('viewCluster').classList.toggle('hidden', tab !== 'cluster');
    if (window.MolyStudio && window.MolyStudio.onTabActivated) {
      window.MolyStudio.onTabActivated(tab);
    }
  }

  $('tabFiles').onclick = () => setExplorerTab('files');
  $('tabTasks').onclick = () => {
    setExplorerTab('tasks');
    if (connState.connected) refreshTasks(true);
  };
  if ($('tabWireless')) $('tabWireless').onclick = () => setExplorerTab('wireless');
  if ($('tabTelemetry')) $('tabTelemetry').onclick = () => setExplorerTab('telemetry');
  if ($('tabCluster')) $('tabCluster').onclick = () => setExplorerTab('cluster');

  async function refreshFilesAndTasks(silent = false) {
    await refreshBoardFiles(silent);
    await refreshTasks(true);
  }

  async function refreshTasks(silent = false) {
    if (!connState.connected) {
      cachedTasks = [];
      renderTaskSummaryAndList();
      return;
    }
    try {
      const res = await fetch('/api/tasks');
      const data = await res.json();
      if (!res.ok) {
        if (!silent) appendSysLine(data.detail || t('msg.errGeneric', { err: res.status }), 'term-warn');
        return;
      }
      cachedTasks = data.tasks || [];
      renderTaskSummaryAndList();
      renderFsUsageAndList();
    } catch (e) {
      if (!silent) appendSysLine(t('msg.errGeneric', { err: e }), 'term-warn');
    }
  }

  function renderTaskSummaryAndList() {
    const listEl = $('taskList');
    if (!connState.connected) {
      $('taskCountBadge').textContent = '0';
      $('taskSummaryText').textContent = t('tasks.summaryIdle');
      listEl.innerHTML = `<div class="fs-empty">${esc(t('tasks.emptyDisconnected'))}</div>`;
      return;
    }
    const userTasks = cachedTasks.filter((tk) => !tk.protected);
    $('taskCountBadge').textContent = String(userTasks.length);
    $('taskSummaryText').textContent = t('tasks.summary', { user: userTasks.length, total: cachedTasks.length });

    if (!cachedTasks.length) {
      listEl.innerHTML = `<div class="fs-empty">${esc(t('tasks.emptyNone'))}</div>`;
      return;
    }
    listEl.innerHTML = '';
    const ordered = [...cachedTasks].sort((a, b) => Number(a.protected) - Number(b.protected) || a.id - b.id);
    for (const tk of ordered) {
      const row = document.createElement('div');
      row.className = 'fs-item' + (!tk.protected ? ' is-running' : '');

      const isPaused = tk.state === 'PAUSED';
      const tagHtml = tk.protected
        ? `<span class="run-tag run-tag-sys">${esc(t('fs.badgeKernel'))}</span>`
        : isPaused
          ? `<span class="run-tag run-tag-paused">${esc(t('fs.badgePaused'))} #${tk.id}</span>`
          : `<span class="run-tag run-tag-on">${esc(t('fs.badgeRun'))} #${tk.id}</span>`;

      const info = document.createElement('div');
      info.className = 'fs-item-info';
      info.innerHTML = `<div class="fs-item-name">${tagHtml}<span title="${esc(tk.name)}">${esc(tk.name)}</span></div><div class="fs-item-sub">${esc(tk.state)} · CPU ${tk.cpu_ms}ms · ${esc(t('tasks.stack'))} ${esc(tk.stack)}</div>`;

      const acts = document.createElement('div');
      acts.className = 'fs-item-acts';
      if (!tk.protected) {
        const btnPR = document.createElement('button');
        btnPR.className = 'fs-mini-btn ' + (isPaused ? 'run-btn' : 'pause-btn');
        btnPR.textContent = isPaused ? '▶' : '⏸';
        btnPR.title = isPaused ? t('tasks.resumeId', { id: tk.id }) : t('tasks.pauseId', { id: tk.id });
        btnPR.onclick = async () => {
          await controlTask(tk.id, isPaused ? 'resume' : 'pause');
        };

        const btnStop = document.createElement('button');
        btnStop.className = 'fs-mini-btn stop-btn';
        btnStop.textContent = '■';
        btnStop.title = t('tasks.killId', { id: tk.id });
        btnStop.onclick = async () => {
          await controlTask(tk.id, 'kill');
        };
        acts.append(btnPR, btnStop);
      }

      row.append(info, acts);
      listEl.appendChild(row);
    }
  }

  async function controlTask(id, action) {
    try {
      const res = await fetch('/api/tasks/action', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ id, action }),
      });
      const data = await res.json();
      if (!res.ok) {
        appendSysLine(data.detail || t('msg.errGeneric', { err: res.status }), 'term-warn');
        await refreshTasks(true);
        return;
      }
      await refreshTasks(true);
    } catch (e) {
      appendSysLine(t('msg.errGeneric', { err: e }), 'term-warn');
    }
  }

  async function stopBoardFile(name) {
    try {
      const res = await fetch('/api/fs/stop', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ name }),
      });
      const data = await res.json();
      if (!res.ok) {
        appendSysLine(data.detail || t('msg.errGeneric', { err: res.status }), 'term-warn');
        await refreshTasks(true);
        return;
      }
      await refreshTasks(true);
    } catch (e) {
      appendSysLine(t('msg.errGeneric', { err: e }), 'term-warn');
    }
  }

  $('btnStopAllTasks').onclick = async () => {
    if (!connState.connected) return;
    try {
      const res = await fetch('/api/tasks/stop_all', { method: 'POST' });
      const data = await res.json();
      if (res.ok) {
        appendSysLine(
          data.stopped_ids.length
            ? t('msg.stoppedAll', { n: data.stopped_ids.length })
            : t('msg.noUserTasks'),
          'term-sys'
        );
        await refreshTasks(true);
      }
    } catch (e) {
      appendSysLine(t('msg.errGeneric', { err: e }), 'term-warn');
    }
  };

  async function refreshBoardFiles(silent = false) {
    if (!connState.connected) {
      cachedFiles = [];
      cachedStats = { used_slots: 0, max_slots: 32, used_bytes: 0 };
      renderFsUsageAndList();
      return;
    }
    try {
      const res = await fetch('/api/fs/list');
      const data = await res.json();
      if (!res.ok) {
        if (!silent) appendSysLine(data.detail || t('msg.errGeneric', { err: res.status }), 'term-warn');
        $('fsList').innerHTML = `<div class="fs-empty">${esc(data.detail || 'Error')}</div>`;
        return;
      }
      cachedStats = data.stats || cachedStats;
      cachedFiles = data.files || [];
      renderFsUsageAndList();
    } catch (e) {
      if (!silent) appendSysLine(t('msg.errGeneric', { err: e }), 'term-warn');
    }
  }

  function renderFsUsageAndList() {
    const listEl = $('fsList');
    $('fsUsageBadge').textContent = t('fs.usage', {
      used: cachedStats.used_slots,
      max: cachedStats.max_slots,
      kb: (cachedStats.used_bytes / 1024).toFixed(1),
    });

    if (!connState.connected) {
      listEl.innerHTML = `<div class="fs-empty">${esc(t('fs.emptyDisconnected'))}</div>`;
      return;
    }
    if (!cachedFiles.length) {
      listEl.innerHTML = `<div class="fs-empty">${t('fs.emptyBoard')}</div>`;
      return;
    }
    listEl.innerHTML = '';
    for (const f of cachedFiles) {
      const instances = cachedTasks.filter((tk) => !tk.protected && tk.name === f.name);
      const running = instances.length > 0;
      const allPaused = running && instances.every((tk) => tk.state === 'PAUSED');

      const row = document.createElement('div');
      row.className =
        'fs-item' +
        (f.name === activeFileName ? ' active' : '') +
        (running ? ' is-running' : '');

      const badgeHtml = running
        ? allPaused
          ? `<span class="run-tag run-tag-paused">${esc(t('fs.badgePaused'))}</span>`
          : `<span class="run-tag run-tag-on">${esc(t('fs.badgeRun'))}${instances.length > 1 ? '×' + instances.length : ''}</span>`
        : '';

      const info = document.createElement('div');
      info.className = 'fs-item-info';
      info.innerHTML = `<div class="fs-item-name" title="${esc(f.name)}">${badgeHtml}<span>${esc(f.name)}</span></div><div class="fs-item-sub">${f.size} B · ${esc(f.crc32)}</div>`;
      info.onclick = () => downloadToEditor(f.name);

      const acts = document.createElement('div');
      acts.className = 'fs-item-acts';

      const btnAuto = document.createElement('button');
      btnAuto.className = 'fs-mini-btn' + (f.autorun ? ' auto-on' : '');
      btnAuto.textContent = t('fs.btnAuto');
      btnAuto.title = f.autorun ? t('fs.autoOnTitle') : t('fs.autoOffTitle');
      btnAuto.onclick = async (e) => {
        e.stopPropagation();
        await toggleFileAutorun(f.name, !f.autorun);
      };

      if (running) {
        const first = instances[0];
        const btnPR = document.createElement('button');
        btnPR.className = 'fs-mini-btn ' + (allPaused ? 'run-btn' : 'pause-btn');
        btnPR.textContent = allPaused ? '▶' : '⏸';
        btnPR.title = allPaused ? t('fs.resumeTitle', { name: f.name }) : t('fs.pauseTitle', { name: f.name });
        btnPR.onclick = async (e) => {
          e.stopPropagation();
          await controlTask(first.id, allPaused ? 'resume' : 'pause');
        };

        const btnStop = document.createElement('button');
        btnStop.className = 'fs-mini-btn stop-btn';
        btnStop.textContent = '■';
        btnStop.title = t('fs.stopTitle', { name: f.name });
        btnStop.onclick = async (e) => {
          e.stopPropagation();
          await stopBoardFile(f.name);
        };
        acts.append(btnAuto, btnPR, btnStop);
      } else {
        const btnRun = document.createElement('button');
        btnRun.className = 'fs-mini-btn run-btn';
        btnRun.textContent = '▶';
        btnRun.title = t('fs.runTitle', { name: f.name });
        btnRun.onclick = async (e) => {
          e.stopPropagation();
          await runBoardFile(f.name);
        };
        acts.append(btnAuto, btnRun);
      }

      const btnDel = document.createElement('button');
      btnDel.className = 'fs-mini-btn del-btn';
      btnDel.textContent = '✕';
      btnDel.title = t('fs.delTitle', { name: f.name });
      btnDel.onclick = async (e) => {
        e.stopPropagation();
        if (running) await stopBoardFile(f.name);
        await deleteBoardFile(f.name);
      };

      acts.append(btnDel);
      row.append(info, acts);
      listEl.appendChild(row);
    }
  }

  async function downloadToEditor(name) {
    try {
      const res = await fetch(`/api/fs/download?name=${encodeURIComponent(name)}`);
      const data = await res.json();
      if (!res.ok) {
        appendSysLine(data.detail || t('msg.errGeneric', { err: res.status }), 'term-warn');
        return;
      }
      activeFileName = data.name;
      $('fileNameInput').value = data.name;
      $('chkFileAutorun').checked = Boolean(data.autorun);
      $('scriptArea').value = data.content;
      $('presetSelect').value = '';
      appendSysLine(t('msg.downloaded', { name: data.name, size: data.size, crc: data.crc32 }), 'term-sys');
      await refreshBoardFiles(true);
    } catch (e) {
      appendSysLine(t('msg.errGeneric', { err: e }), 'term-warn');
    }
  }

  async function uploadCurrentFile(runAfter = false) {
    const name = $('fileNameInput').value.trim();
    const content = $('scriptArea').value;
    const autorun = $('chkFileAutorun').checked;
    if (!name) {
      appendSysLine(t('msg.needFileName'), 'term-warn');
      return;
    }
    if (!connState.connected) {
      appendSysLine(t('msg.needConnect'), 'term-warn');
      return;
    }
    const b1 = $('btnUploadFile');
    const b2 = $('btnUploadAndRun');
    b1.disabled = true;
    b2.disabled = true;
    try {
      const res = await fetch('/api/fs/upload', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ name, content, autorun, run_after: runAfter }),
      });
      const data = await res.json();
      if (!res.ok) {
        appendSysLine(data.detail || t('msg.errGeneric', { err: res.status }), 'term-warn');
        return;
      }
      activeFileName = data.name;
      if (runAfter) {
        // Let the newly spawned task print its startup banner before silent fs/ps refresh
        setTimeout(() => refreshFilesAndTasks(true), 350);
      } else {
        await refreshBoardFiles(true);
      }
    } catch (e) {
      appendSysLine(t('msg.errGeneric', { err: e }), 'term-warn');
    } finally {
      b1.disabled = false;
      b2.disabled = false;
    }
  }

  async function toggleFileAutorun(name, enable) {
    try {
      const res = await fetch('/api/fs/autorun', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ name, enable }),
      });
      const data = await res.json();
      if (!res.ok) {
        appendSysLine(data.detail || t('msg.errGeneric', { err: res.status }), 'term-warn');
        return;
      }
      if ($('fileNameInput').value.trim() === name) {
        $('chkFileAutorun').checked = enable;
      }
      await refreshBoardFiles(true);
    } catch (e) {
      appendSysLine(t('msg.errGeneric', { err: e }), 'term-warn');
    }
  }

  async function runBoardFile(name) {
    try {
      const res = await fetch('/api/fs/run', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ name }),
      });
      if (!res.ok) {
        const data = await res.json();
        appendSysLine(data.detail || t('msg.errGeneric', { err: res.status }), 'term-warn');
      } else {
        setTimeout(() => refreshTasks(true), 220);
      }
    } catch (e) {
      appendSysLine(t('msg.errGeneric', { err: e }), 'term-warn');
    }
  }

  async function deleteBoardFile(name) {
    try {
      const res = await fetch('/api/fs/delete', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ name }),
      });
      const data = await res.json();
      if (!res.ok) {
        appendSysLine(data.detail || t('msg.errGeneric', { err: res.status }), 'term-warn');
        return;
      }
      await refreshBoardFiles(true);
    } catch (e) {
      appendSysLine(t('msg.errGeneric', { err: e }), 'term-warn');
    }
  }

  // --- 基础 API ---
  async function refreshInfo() {
    try {
      const res = await fetch('/api/info');
      const data = await res.json();
      $('osVersionBadge').textContent = `v${data.local_os_version}`;
      if (!$('ghRepo').value.trim()) {
        $('ghRepo').value = data.default_repo;
      }
      updateQemuUi(data.qemu);
    } catch (e) {
      console.error(e);
    }
  }

  function updateQemuUi(q) {
    qemuState = q || { running: false, port: 4320, pid: null };
    const running = Boolean(qemuState.running);
    const btn = $('btnQemuToggle');
    const hint = $('qemuStatusHint');
    if (running) {
      btn.textContent = t('top.qemuStop');
      btn.classList.add('btn-danger');
      btn.classList.remove('btn-secondary');
      hint.textContent = `${t('qemu.runningHint', { port: qemuState.port, pid: qemuState.pid })} [${qemuState.board || 'esp32c3'}]`;
    } else {
      btn.textContent = t('top.qemuStart');
      btn.classList.remove('btn-danger');
      btn.classList.add('btn-secondary');
      hint.textContent = t('qemu.stoppedHint');
    }
  }

  async function refreshPorts() {
    try {
      const res = await fetch('/api/ports');
      const data = await res.json();
      cachedPorts = data.ports || [];
      renderPortsDropdown();
    } catch (e) {
      $('portHint').textContent = t('conn.portScanErr', { err: e });
    }
  }

  function renderPortsDropdown() {
    const sel = $('portSelect');
    const prev = sel.value;
    sel.innerHTML = '';
    if (!cachedPorts.length) {
      const opt = document.createElement('option');
      opt.value = '';
      opt.textContent = t('conn.portNone');
      sel.appendChild(opt);
      $('portHint').textContent = t('conn.portNoneHint');
      return;
    }
    for (const p of cachedPorts) {
      const opt = document.createElement('option');
      opt.value = p.device;
      const star = p.recommended ? ' ★' : '';
      opt.textContent = `${p.device} — ${p.badge}${star}`;
      opt.dataset.desc = `${p.description} (${p.vid || '?'}:${p.pid || '?'})`;
      sel.appendChild(opt);
    }
    if (prev && [...sel.options].some((o) => o.value === prev)) {
      sel.value = prev;
    }
    updatePortHint();
  }

  function updatePortHint() {
    const sel = $('portSelect');
    const opt = sel.selectedOptions[0];
    $('portHint').textContent =
      opt && opt.dataset.desc ? opt.dataset.desc : t('conn.portChoose');
  }

  async function refreshFirmware(selectId = null) {
    try {
      const res = await fetch('/api/firmware');
      const data = await res.json();
      cachedFirmware = data.firmware || [];
      renderFirmwareDropdown(selectId);
    } catch (e) {
      $('fwMeta').textContent = t('flash.fwErr', { err: e });
    }
  }

  function renderFirmwareDropdown(selectId = null) {
    const sel = $('fwSelect');
    const prev = selectId || sel.value;
    sel.innerHTML = '';
    if (!cachedFirmware.length) {
      const opt = document.createElement('option');
      opt.value = '';
      opt.textContent = t('flash.fwNone');
      sel.appendChild(opt);
      $('fwMeta').textContent = t('flash.fwNoneHint');
      return;
    }
    for (const f of cachedFirmware) {
      const opt = document.createElement('option');
      opt.value = f.id;
      opt.textContent = `${f.name} [${f.version}]`;
      opt.dataset.kb = (f.size / 1024).toFixed(0);
      opt.dataset.mod = f.modified;
      sel.appendChild(opt);
    }
    if (prev && [...sel.options].some((o) => o.value === prev)) {
      sel.value = prev;
    }
    updateFwMeta();
  }

  function updateFwMeta() {
    const opt = $('fwSelect').selectedOptions[0];
    $('fwMeta').textContent =
      opt && opt.dataset.kb
        ? t('flash.fwMeta', { kb: opt.dataset.kb, mod: opt.dataset.mod })
        : '—';
  }

  // --- 模式切换 ---
  function setModeTab(mode) {
    $('tabSerial').classList.toggle('active', mode === 'serial');
    $('tabTcp').classList.toggle('active', mode === 'tcp');
    $('paneSerial').classList.toggle('hidden', mode !== 'serial');
    $('paneTcp').classList.toggle('hidden', mode !== 'tcp');
  }

  $('tabSerial').onclick = () => setModeTab('serial');
  $('tabTcp').onclick = () => setModeTab('tcp');
  $('portSelect').onchange = updatePortHint;
  $('fwSelect').onchange = updateFwMeta;
  $('btnRefreshPorts').onclick = refreshPorts;
  $('btnRefreshFw').onclick = () => refreshFirmware();

  // --- 连接按钮 ---
  $('btnConnectSerial').onclick = () => {
    if (connState.connected && connState.mode === 'serial') {
      wsSend({ cmd: 'disconnect' });
      return;
    }
    const port = $('portSelect').value;
    if (!port) {
      appendSysLine(t('msg.needPort'), 'term-warn');
      return;
    }
    wsSend({
      cmd: 'connect_serial',
      port,
      baud: parseInt($('baudSelect').value, 10),
      auto_reconnect: $('chkAutoReconnect').checked,
    });
  };

  $('btnHwReset').onclick = () => wsSend({ cmd: 'reset_hw' });

  $('btnConnectTcp').onclick = () => {
    if (connState.connected && connState.mode === 'tcp') {
      wsSend({ cmd: 'disconnect' });
      return;
    }
    wsSend({
      cmd: 'connect_tcp',
      host: $('tcpHost').value.trim() || '127.0.0.1',
      port: parseInt($('tcpPort').value, 10) || 4320,
    });
  };

  async function startQemu(andConnect = false) {
    const port = parseInt($('tcpPort').value, 10) || 4320;
    const board = $('qemuBoardSelect') ? $('qemuBoardSelect').value : 'esp32c3';
    const btn = $('btnQemuToggle');
    const btnCombo = $('btnStartAndConnectQemu');
    btn.disabled = true;
    btnCombo.disabled = true;
    appendTaskLog(t('msg.qemuStarting', { port }));
    try {
      const res = await fetch('/api/qemu/start', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ port, board }),
      });
      const data = await res.json();
      updateQemuUi(data);
      if (data.running) {
        appendTaskLog(t('msg.qemuReady', { port, pid: data.pid }));
        if (andConnect) {
          wsSend({ cmd: 'connect_tcp', host: '127.0.0.1', port });
        }
      } else {
        appendTaskLog(t('msg.qemuFail', { logs: (data.recent_logs || []).join('\n') }));
      }
    } catch (e) {
      appendTaskLog(t('msg.errGeneric', { err: e }));
    } finally {
      btn.disabled = false;
      btnCombo.disabled = false;
    }
  }

  async function stopQemu() {
    const btn = $('btnQemuToggle');
    btn.disabled = true;
    try {
      const res = await fetch('/api/qemu/stop', { method: 'POST' });
      const data = await res.json();
      updateQemuUi(data);
      appendTaskLog(t('msg.qemuStopped'));
    } finally {
      btn.disabled = false;
    }
  }

  $('btnQemuToggle').onclick = () => (qemuState.running ? stopQemu() : startQemu(false));
  $('btnStartAndConnectQemu').onclick = () => {
    setModeTab('tcp');
    const wantBoard = $('qemuBoardSelect') ? $('qemuBoardSelect').value : 'esp32c3';
    const wantPort = parseInt($('tcpPort').value, 10) || 4320;
    if (qemuState.running && qemuState.board === wantBoard && qemuState.port === wantPort) {
      wsSend({
        cmd: 'connect_tcp',
        host: $('tcpHost').value.trim() || '127.0.0.1',
        port: wantPort,
      });
    } else {
      startQemu(true);
    }
  };

  // --- 一键烧录固件 ---
  $('btnFlash').onclick = () => {
    const port = $('portSelect').value;
    const fwId = $('fwSelect').value;
    if (!port) {
      appendTaskLog(t('flash.noPort'));
      return;
    }
    if (!fwId) {
      appendTaskLog(t('flash.noFw'));
      return;
    }

    const btn = $('btnFlash');
    btn.disabled = true;
    flashState = { status: 'flashing', percent: 2 };
    renderFlashProgress();

    const proto = location.protocol === 'https:' ? 'wss' : 'ws';
    const ws = new WebSocket(`${proto}://${location.host}/ws/flash`);
    ws.onopen = () => {
      ws.send(
        JSON.stringify({
          port,
          baud: parseInt($('flashBaud').value, 10),
          firmware_id: fwId,
          erase: $('chkEraseFlash').checked,
          auto_connect: $('chkPostConnect').checked,
        })
      );
    };
    ws.onmessage = (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.type === 'log') {
        appendTaskLog(msg.line);
        if (typeof msg.percent === 'number') {
          flashState = { status: 'flashing', percent: Math.min(99, msg.percent) };
          renderFlashProgress();
        }
      } else if (msg.type === 'done') {
        appendTaskLog(
          msg.ok ? t('flash.logOk', { msg: msg.msg }) : t('flash.logFail', { msg: msg.msg })
        );
        if (msg.ok) {
          flashState = { status: 'ok', percent: 100 };
          renderFlashProgress();
          appendSysLine(msg.msg, 'term-sys');
        } else {
          flashState = { status: 'fail', percent: flashState.percent };
          renderFlashProgress();
          appendSysLine(msg.msg, 'term-warn');
        }
        btn.disabled = false;
        ws.close();
      }
    };
    ws.onerror = () => {
      appendTaskLog(t('flash.wsErr'));
      flashState = { status: 'fail', percent: flashState.percent };
      renderFlashProgress();
      btn.disabled = false;
    };
  };

  // --- WSL2 本地编译 ---
  $('btnBuildWsl').onclick = () => {
    const btn = $('btnBuildWsl');
    btn.disabled = true;
    btn.textContent = t('top.building');
    const proto = location.protocol === 'https:' ? 'wss' : 'ws';
    const ws = new WebSocket(`${proto}://${location.host}/ws/build`);
    ws.onmessage = (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.type === 'log') {
        appendTaskLog(msg.line);
      } else if (msg.type === 'done') {
        appendTaskLog(
          msg.ok ? t('msg.buildOk', { msg: msg.msg }) : t('msg.buildErr', { msg: msg.msg })
        );
        btn.disabled = false;
        btn.textContent = t('top.buildWsl');
        if (msg.ok) {
          refreshFirmware('local:moly-esp32c3-flash.bin');
          refreshInfo();
        }
        ws.close();
      }
    };
    ws.onerror = () => {
      btn.disabled = false;
      btn.textContent = t('top.buildWsl');
    };
  };

  // --- GitHub Releases 检查更新与下载 ---
  $('btnCheckGithub').onclick = async () => {
    const repo = $('ghRepo').value.trim();
    const box = $('ghResult');
    const badge = $('ghBadge');
    const btn = $('btnCheckGithub');
    btn.disabled = true;
    badge.dataset.checked = '1';
    badge.className = 'pill pill-muted';
    badge.textContent = t('gh.checking');
    box.textContent = t('gh.querying', { repo });

    try {
      const res = await fetch('/api/github/check', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ repo }),
      });
      const data = await res.json();

      if (!data.ok) {
        badge.className = 'pill pill-warn';
        badge.textContent = t('gh.failed');
        box.textContent = data.message || t('gh.failed');
        return;
      }

      if (data.status === 'no_releases') {
        badge.className = 'pill pill-ok';
        badge.textContent = t('gh.connected');
        box.innerHTML = `<div>${t('gh.connectedNoRel', { repo: esc(data.repo), local: esc(data.local_version) })}</div><div style="margin-top:4px;color:#94a3b8">${esc(data.message)}</div>`;
        return;
      }

      const isUpd = data.status === 'update_available';
      badge.className = isUpd ? 'pill pill-warn' : 'pill pill-ok';
      badge.textContent = isUpd
        ? t('gh.updateAvail', { tag: data.tag })
        : t('gh.upToDate', { tag: data.tag });

      let html = `<div>${t('gh.verLine', { name: esc(data.name), tag: esc(data.tag), local: esc(data.local_version) })}</div>`;
      if (data.assets && data.assets.length) {
        for (const a of data.assets) {
          html += `<div class="gh-asset"><span>${esc(a.name)} (${(a.size / 1024).toFixed(0)} KiB)</span><button class="btn btn-primary btn-xs gh-dl-btn" data-tag="${esc(data.tag)}" data-name="${esc(a.name)}" data-url="${esc(a.download_url)}">${esc(t('gh.dlBtn'))}</button></div>`;
        }
      } else {
        html += `<div style="margin-top:4px;color:#94a3b8">${esc(t('gh.noBin'))}</div>`;
      }
      box.innerHTML = html;

      box.querySelectorAll('.gh-dl-btn').forEach((dlBtn) => {
        dlBtn.onclick = async () => {
          dlBtn.disabled = true;
          dlBtn.textContent = t('gh.dlIng');
          try {
            const dRes = await fetch('/api/github/download', {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify({
                tag: dlBtn.dataset.tag,
                name: dlBtn.dataset.name,
                download_url: dlBtn.dataset.url,
              }),
            });
            const dData = await dRes.json();
            if (dData.ok) {
              dlBtn.textContent = t('gh.dlOk');
              appendTaskLog(t('msg.ghSaved', { name: dData.name, size: dData.size.toLocaleString() }));
              await refreshFirmware(dData.id);
            } else {
              dlBtn.textContent = t('gh.dlFail');
              dlBtn.disabled = false;
            }
          } catch (_) {
            dlBtn.textContent = t('gh.dlErr');
            dlBtn.disabled = false;
          }
        };
      });
    } catch (e) {
      badge.className = 'pill pill-warn';
      badge.textContent = t('gh.netErr');
      box.textContent = t('gh.reqErr', { err: e });
    } finally {
      btn.disabled = false;
    }
  };

  // --- 终端交互（含多行剪贴板自动识别与按序逐行派发） ---
  function dispatchMultiLinePaste(rawText) {
    if (!connState.connected) {
      appendSysLine(t('msg.needConnect'), 'term-warn');
      return;
    }
    const nonEmpty = rawText
      .replace(/\r\n/g, '\n')
      .replace(/\r/g, '\n')
      .split('\n')
      .filter((l) => l.trim().length > 0);
    if (!nonEmpty.length) return;
    if (nonEmpty.length > 1) {
      appendSysLine(t('msg.pastedLines', { n: nonEmpty.length }), 'term-sys');
    }
    wsSend({ cmd: 'send_script', script: nonEmpty.join('\n') });
  }

  function sendSingleInput() {
    const input = $('cmdInput');
    const val = input.value;
    const mode = $('sendMode').value;
    if (!connState.connected) {
      appendSysLine(t('msg.needConnect'), 'term-warn');
      return;
    }
    if (mode === 'hex') {
      wsSend({ cmd: 'send_hex', hex: val });
    } else if (/[\r\n]/.test(val)) {
      dispatchMultiLinePaste(val);
    } else {
      wsSend({ cmd: 'send', data: val + '\r' });
    }
    if (val.trim()) {
      cmdHistory.unshift(val);
      if (cmdHistory.length > 80) cmdHistory.pop();
      histIdx = -1;
    }
    input.value = '';
  }

  // 拦截输入框多行粘贴：浏览器 <input type="text"> 默认会吞掉所有换行符导致拼成一行注释！
  $('cmdInput').addEventListener('paste', (e) => {
    if ($('sendMode').value !== 'text') return;
    const pasted = (e.clipboardData || window.clipboardData).getData('text') || '';
    if (/[\r\n]/.test(pasted)) {
      e.preventDefault();
      const prefix = $('cmdInput').value;
      $('cmdInput').value = '';
      dispatchMultiLinePaste(prefix ? `${prefix}${pasted}` : pasted);
    }
  });

  // 也允许直接在终端黑框区域按 Ctrl+V 粘贴（单行或多行均自动逐行运行）
  termEl.addEventListener('paste', (e) => {
    const pasted = (e.clipboardData || window.clipboardData).getData('text') || '';
    if (!pasted) return;
    e.preventDefault();
    if (/[\r\n]/.test(pasted)) {
      dispatchMultiLinePaste(pasted);
    } else if (connState.connected) {
      wsSend({ cmd: 'send', data: pasted });
    } else {
      appendSysLine(t('msg.needConnect'), 'term-warn');
    }
  });

  $('btnSendCmd').onclick = sendSingleInput;
  $('cmdInput').addEventListener('keydown', (e) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      sendSingleInput();
    } else if (e.key === 'ArrowUp') {
      if (cmdHistory.length && histIdx + 1 < cmdHistory.length) {
        histIdx++;
        $('cmdInput').value = cmdHistory[histIdx];
      }
      e.preventDefault();
    } else if (e.key === 'ArrowDown') {
      if (histIdx > 0) {
        histIdx--;
        $('cmdInput').value = cmdHistory[histIdx];
      } else {
        histIdx = -1;
        $('cmdInput').value = '';
      }
      e.preventDefault();
    } else if (e.ctrlKey && e.key.toLowerCase() === 'c' && !window.getSelection().toString()) {
      wsSend({ cmd: 'send', data: '\x03' });
      e.preventDefault();
    }
  });

  document.querySelectorAll('.chip[data-cmd]').forEach((btn) => {
    btn.onclick = () => {
      if (!connState.connected) {
        appendSysLine(t('msg.needConnect'), 'term-warn');
        return;
      }
      wsSend({ cmd: 'send', data: btn.dataset.cmd + '\r' });
    };
  });

  $('btnCtrlC').onclick = () => wsSend({ cmd: 'send', data: '\x03' });
  $('btnClearTerm').onclick = () => {
    termEl.innerHTML = '';
    rawLogBuffer = '';
  };
  $('btnClearTaskLog').onclick = () => {
    $('taskLog').textContent = '';
    taskLogPristine = false;
  };
  $('btnSaveLog').onclick = () => {
    const blob = new Blob([rawLogBuffer], { type: 'text/plain;charset=utf-8' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = `moly-os-log-${new Date().toISOString().replace(/[:.]/g, '-')}.txt`;
    a.click();
    URL.revokeObjectURL(a.href);
  };

  $('btnFsRefresh').onclick = () => refreshFilesAndTasks(false);
  $('btnFsNew').onclick = () => {
    activeFileName = '';
    $('fileNameInput').value = 'new_app.moly';
    $('chkFileAutorun').checked = false;
    $('scriptArea').value = '// New MolyFS program\n';
    $('presetSelect').value = '';
    $('fileNameInput').focus();
  };

  $('presetSelect').onchange = () => {
    const key = $('presetSelect').value;
    if (key && TEMPLATES[key]) {
      const tpl = TEMPLATES[key];
      activeFileName = tpl.name;
      $('fileNameInput').value = tpl.name;
      $('chkFileAutorun').checked = tpl.autorun;
      $('scriptArea').value = tpl.code;
    }
  };

  $('btnUploadFile').onclick = () => uploadCurrentFile(false);
  $('btnUploadAndRun').onclick = () => uploadCurrentFile(true);

  $('btnExportLocal').onclick = () => {
    const name = $('fileNameInput').value.trim() || 'program.moly';
    const blob = new Blob([$('scriptArea').value], { type: 'text/plain;charset=utf-8' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = name;
    a.click();
    URL.revokeObjectURL(a.href);
  };

  $('btnSendScript').onclick = () => {
    const text = $('scriptArea').value.trim();
    if (!text) return;
    if (!connState.connected) {
      appendSysLine(t('msg.needConnect'), 'term-warn');
      return;
    }
    const firstCodeLine = text
      .split(/\r?\n/)
      .map((l) => l.trim())
      .find((l) => l && !l.startsWith('//') && !l.startsWith('#'));
    const startsWithRepl = firstCodeLine === 'repl' || firstCodeLine === 'stream';
    const payload = !inRepl && !startsWithRepl ? `repl\n${text}` : text;
    wsSend({ cmd: 'send_script', script: payload });
  };

  // --- 可拖拽分隔条（支持侧边栏宽、底部工作区高、文件栏宽，自动记忆） ---
  function initResizer({ handleId, targetId, axis, invert, min, maxFn, storageKey, defaultSize }) {
    const handle = $(handleId);
    const target = $(targetId);
    if (!handle || !target) return;

    const prop = axis === 'x' ? 'width' : 'height';

    try {
      const saved = parseInt(localStorage.getItem(storageKey) || '', 10);
      if (!isNaN(saved) && saved >= min) {
        target.style[prop] = `${Math.min(saved, maxFn())}px`;
      }
    } catch (_) {}

    handle.ondblclick = () => {
      target.style[prop] = `${defaultSize}px`;
      try {
        localStorage.removeItem(storageKey);
      } catch (_) {}
    };

    handle.onmousedown = (e) => {
      e.preventDefault();
      const startPos = axis === 'x' ? e.clientX : e.clientY;
      const startSize = axis === 'x' ? target.getBoundingClientRect().width : target.getBoundingClientRect().height;
      handle.classList.add('dragging');
      document.body.classList.add(axis === 'x' ? 'resizing-v' : 'resizing-h');

      const onMove = (ev) => {
        const curr = axis === 'x' ? ev.clientX : ev.clientY;
        const delta = invert ? startPos - curr : curr - startPos;
        const clamped = Math.max(min, Math.min(maxFn(), Math.round(startSize + delta)));
        target.style[prop] = `${clamped}px`;
      };

      const onUp = () => {
        handle.classList.remove('dragging');
        document.body.classList.remove(axis === 'x' ? 'resizing-v' : 'resizing-h');
        document.removeEventListener('mousemove', onMove);
        document.removeEventListener('mouseup', onUp);
        const finalSize = Math.round(
          axis === 'x' ? target.getBoundingClientRect().width : target.getBoundingClientRect().height
        );
        try {
          localStorage.setItem(storageKey, String(finalSize));
        } catch (_) {}
      };

      document.addEventListener('mousemove', onMove);
      document.addEventListener('mouseup', onUp);
    };
  }

  initResizer({
    handleId: 'splitSidebar',
    targetId: 'sidebar',
    axis: 'x',
    invert: false,
    min: 240,
    maxFn: () => Math.min(520, Math.floor(window.innerWidth * 0.5)),
    storageKey: 'moly_w_sidebar',
    defaultSize: 320,
  });

  initResizer({
    handleId: 'splitVertical',
    targetId: 'bottomPane',
    axis: 'y',
    invert: true,
    min: 160,
    maxFn: () => Math.max(240, Math.floor(window.innerHeight * 0.78)),
    storageKey: 'moly_h_bottom',
    defaultSize: 320,
  });

  initResizer({
    handleId: 'splitExplorer',
    targetId: 'explorerPane',
    axis: 'x',
    invert: false,
    min: 195,
    maxFn: () => Math.min(480, Math.floor($('bottomPane').getBoundingClientRect().width * 0.55)),
    storageKey: 'moly_w_explorer',
    defaultSize: 268,
  });

  // --- 侧边栏收起 / 展开 ---
  function updateSidebarToggleTitle() {
    const collapsed = $('sidebar').classList.contains('collapsed');
    $('btnToggleSidebar').title = collapsed ? t('sidebar.expand') : t('sidebar.collapse');
  }

  function applySidebarState(collapsed) {
    const sb = $('sidebar');
    const btn = $('btnToggleSidebar');
    sb.classList.toggle('collapsed', collapsed);
    btn.classList.toggle('is-collapsed', collapsed);
    updateSidebarToggleTitle();
    try {
      localStorage.setItem('moly_sidebar_collapsed', collapsed ? '1' : '0');
    } catch (_) {}
  }

  $('btnToggleSidebar').onclick = () => {
    applySidebarState(!$('sidebar').classList.contains('collapsed'));
  };

  document.addEventListener('keydown', (e) => {
    if (e.ctrlKey && e.key.toLowerCase() === 'b') {
      e.preventDefault();
      applySidebarState(!$('sidebar').classList.contains('collapsed'));
    }
  });

  try {
    if (localStorage.getItem('moly_sidebar_collapsed') === '1') {
      applySidebarState(true);
    }
  } catch (_) {}

  // 🦀 Standard Rust -> Wasm32 `.mapp` Compile & Push
  const btnCompileMapp = $('btnCompileMapp');
  if (btnCompileMapp) {
    btnCompileMapp.onclick = async () => {
      const name = $('fileNameInput').value.trim() || 'hello.rs';
      const source = $('scriptArea').value;
      const autorun = $('chkFileAutorun').checked;
      btnCompileMapp.disabled = true;
      try {
        const res = await fetch('/api/mapp/compile_push', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ name, source, mode: 'auto', autorun, run_after: true }),
        });
        const data = await res.json();
        if (!res.ok) {
          appendSysLine(data.detail || `Compile failed (${res.status})`, 'term-warn');
          return;
        }
        if (data.compiled_only) {
          appendSysLine(
            `Compiled ${data.name} (${data.size} B in ${data.compile_ms} ms) — connect a board to run!`,
            'term-ok',
          );
        } else if (data.mode === 'flash') {
          setTimeout(() => refreshFilesAndTasks(true), 350);
        }
      } catch (e) {
        appendSysLine(String(e), 'term-warn');
      } finally {
        btnCompileMapp.disabled = false;
      }
    };
  }

  // Subtle Moly pumpkin charm easter egg: click to send `abayo`
  const btnMolyCharm = $('btnMolyCharm');
  if (btnMolyCharm) {
    let blushTimer = null;
    btnMolyCharm.onclick = () => {
      btnMolyCharm.classList.add('blush');
      if (blushTimer) clearTimeout(blushTimer);
      blushTimer = setTimeout(() => btnMolyCharm.classList.remove('blush'), 900);
      if (connState.connected) {
        wsSend({ cmd: 'send', data: 'abayo\r' });
      } else {
        appendSysLine('[Moly 🎃] (≧▽≦)y', 'term-ok');
      }
    };
  }

  // Expose clean extension hook for iot_v1.js (Wireless / MQTT / LAN OTA / Telemetry / Multi-Board)
  window.MolyStudio = {
    isConnected: () => Boolean(connState.connected),
    sysLine: (msg, cls) => appendSysLine(msg, cls),
    t,
    refreshFiles: (silent) => refreshBoardFiles(silent),
    onConnected: null,
    onDisconnected: null,
    onRxPlain: null,
    onTabActivated: null,
  };

  // 默认载入 8 外设全家桶模板
  $('scriptArea').value = TEMPLATES.full_house.code;

  // 应用初始语言并启动初始化
  applyLanguage(currentLang);
  initTerminalWs();
  refreshInfo();
  refreshPorts();
  refreshFirmware();
})();
