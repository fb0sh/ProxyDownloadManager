const REPO = 'fb0sh/ProxyDownloadManager';
const RELEASES_PAGE = `https://github.com/${REPO}/releases/latest`;
const RELEASES_API = `https://api.github.com/repos/${REPO}/releases/latest`;
const ALLOWED_DOWNLOAD_ORIGIN = 'https://github.com';
const ALLOWED_DOWNLOAD_PATH_PREFIX = `/${REPO}/releases/download/`;

const SHOTS = {
  main: {
    src: 'screenshots/main-window.png',
    width: 2080,
    height: 1200,
    titleKey: 'tabMain',
    altKey: 'altMain',
    captionKey: 'captionMain',
  },
  new: {
    src: 'screenshots/new-download.png',
    width: 1200,
    height: 1016,
    titleKey: 'tabNew',
    altKey: 'altNew',
    captionKey: 'captionNew',
  },
  details: {
    src: 'screenshots/details.png',
    width: 1240,
    height: 580,
    titleKey: 'tabDetails',
    altKey: 'altDetails',
    captionKey: 'captionDetails',
  },
  settings: {
    src: 'screenshots/settings.png',
    width: 2080,
    height: 1200,
    titleKey: 'tabSettings',
    altKey: 'altSettings',
    captionKey: 'captionSettings',
  },
};

const I18N = {
  zh: {
    htmlLang: 'zh-CN',
    pageTitle: 'ProxyDownloadManager — 纯 Rust 原生多代理下载管理器',
    pageDesc: '纯 Rust + CPUI 原生 CPU 渲染桌面下载管理器。每下载独立 HTTP/SOCKS5 代理、64 线程动态尾块窃取、HLS 合并、内置浏览器扩展、一键自更新，单文件约 7 MB。',
    skipToContent: '跳到正文',
    navPrimary: '主导航',
    navScreens: '界面预览',
    navCapabilities: '核心特性',
    navDownloads: '便携下载',
    langSwitchLabel: '语言切换',
    iconAlt: 'ProxyDownloadManager 应用图标',
    heroTitle: '每个下载任务，独立选择代理',
    heroSubtitle: '纯 Rust 与 CPUI 构建的原生 CPU 渲染桌面下载管理器。零 WebView、零 Electron，约 7 MB 免安装单文件，为多代理与高并发下载而生。',
    downloadLatest: '下载最新版本',
    downloadFor: (osName) => `下载 ${osName} 版`,
    allPlatforms: '全部平台与扩展',
    viewReleases: 'Releases',
    releaseFallbackNote: '免安装便携运行：Windows 单文件 .exe、macOS .app.zip、Linux .tar.gz。',
    releaseLoadedNote: (tag, dateStr) => `最新正式版 ${tag}${dateStr ? ` · 发布于 ${dateStr}` : ''} · 免安装便携运行，支持应用内一键自更新。`,
    factBinaryLabel: '单文件体积',
    factEngineLabel: '渲染引擎',
    factProxyLabel: '代理协议',
    factConnLabel: '并发连接',
    screensTablistLabel: '应用界面视图',
    tabMain: '主窗口',
    tabNew: '新建下载',
    tabDetails: '下载详情',
    tabSettings: '设置与代理',
    clickToZoom: '点击截图可全尺寸查看',
    zoomMain: '全尺寸查看主窗口截图',
    zoomNew: '全尺寸查看新建下载窗口截图',
    zoomDetails: '全尺寸查看下载详情窗口截图',
    zoomSettings: '全尺寸查看设置窗口截图',
    altMain: 'ProxyDownloadManager 主窗口：Winc 浅色圆角浮岛界面，展示任务列表、每任务独立代理列、实时速度、搜索过滤与状态栏',
    altNew: 'ProxyDownloadManager 新建下载窗口：URL 自动探测文件大小与 Range 断点续传支持、代理与连接数选择、高级请求头编辑',
    altDetails: 'ProxyDownloadManager 下载详情窗口：总进度条、8 连接实时分片进度条、系统文件图标，底部可实时切换代理、连接数与限速',
    altSettings: 'ProxyDownloadManager 设置窗口：Winc 双栏分类导航与分组键值卡片，配置下载目录、默认线程、同时任务数、重试次数与代理管理',
    captionMain: 'Winc 浅色无边框浮岛主窗口：分段筛选标签、每任务独立代理列、全局限速与底部实时状态栏。',
    captionNew: '异步 URL 探测实时展示文件大小、类型、Range 续传与最终重定向地址；支持单任务选代理、连接数与可编辑请求头。',
    captionDetails: '横向紧凑详情窗一屏掌握状态、速度、代理与各连接分片进度；下载进行中可直接切换代理、调整连接数与限速。',
    captionSettings: 'Winc 双栏分类设置与分组卡片：配置下载目录、默认线程、同时下载任务上限、重试策略、HTTP/SOCKS5 代理库与应用偏好。',
    capTitle: '核心能力',
    capSubtitle: '核心引擎 pdm-core 与桌面界面 pdm-app 完全解耦，全部用纯 Rust 编写，专注稳定吞吐与原生轻量体验。',
    capProxyTitle: '每下载独立代理',
    capProxyDesc: '每个任务可单独指定直连或已配置的 HTTP / SOCKS5 代理（含认证）。直连模式显式禁用系统代理环境变量，探测 3 秒无响应自动回退默认代理。',
    capRangeTitle: '多线程 Range 与动态尾块窃取',
    capRangeDesc: '支持 1–64 连接或吞吐自适应 Auto，基于 SpanLease 区间租约在运行中对半切分慢速尾块（1 MiB 粒度），消除长尾拖速；ProgressLedger 保证断点续传与崩溃恢复零空洞。',
    capHlsTitle: 'HLS 流媒体分片合并',
    capHlsDesc: '解析未加密 m3u8 主/子播放列表，支持多清晰度选择与 fMP4（#EXT-X-MAP）初始化头，8 路滑动窗口并发拉取并自动合并为可播放的 .mp4 / .ts。',
    capExtTitle: '编译内置浏览器扩展',
    capExtDesc: 'Chrome / Edge / Firefox（MV3）扩展直接编译内嵌在可执行文件中，启动即按版本自动同步到应用数据目录。通过本地 ws://127.0.0.1:18999 传递真实请求头与媒体嗅探列表。',
    capUpdateTitle: 'Winc 风格自动更新（直连或代理）',
    capUpdateDesc: '后台静默检查新版本并在状态栏右下角呈现柔和蓝底更新胶囊；点击可选择直连或任一已配置代理下载，原地显示环形进度，完成后一键原子替换重启。',
    capNativeTitle: '纯 Rust + CPUI 原生速度',
    capNativeDesc: '基于 CPUI 0.5 纯 CPU 渲染，无 WebView2 / Chromium 运行时与 GPU 上下文负担；约 7 MB 单文件冷启动即开，集成系统托盘、全局快捷键与原生文件图标。',
    dlTitle: '便携下载',
    dlSubtitle: '全部平台均为免安装可执行产物，自动从 GitHub Releases 获取最新构建。',
    dlTableCaption: '各平台便携可执行文件与浏览器扩展下载列表',
    colPlatform: '平台',
    colArtifact: '产物形式',
    colSize: '大小',
    colAction: '获取',
    artWin: '单文件便携 .exe（内置浏览器扩展）',
    artMacArm: '便携 .app.zip（aarch64）',
    artMacX64: '便携 .app.zip（x86_64）',
    artLinux: '便携 .tar.gz（含二进制与 extensions/）',
    rowEdgeStore: 'Microsoft Edge 商店',
    artEdgeStore: '官方扩展商店一键安装并自动更新（推荐）',
    edgeStoreBtn: '前往商店',
    rowExtensions: '浏览器扩展独立包',
    artExt: 'Chrome / Edge / Firefox .zip（应用已内置，按需单下）',
    dlBtn: '下载',
    extTip: 'Edge 用户推荐直接从 Microsoft Edge 商店一键安装并自动更新；桌面端同样内置 Chrome / Edge / Firefox 扩展，可在应用内点击工具栏「浏览器 → 打开扩展目录」手动加载。',
    footerChangelog: '更新日志',
    footerPrivacy: '隐私政策',
    closeLabel: '关闭',
  },
  en: {
    htmlLang: 'en',
    pageTitle: 'ProxyDownloadManager — Pure Rust Native Multi-Proxy Download Manager',
    pageDesc: 'Pure Rust + CPUI native CPU-rendered desktop download manager. Per-download HTTP/SOCKS5 proxies, 64-connection work stealing, HLS merge, built-in browser extensions, one-click self-update in a ~7 MB portable binary.',
    skipToContent: 'Skip to main content',
    navPrimary: 'Primary',
    navScreens: 'Interface',
    navCapabilities: 'Highlights',
    navDownloads: 'Downloads',
    langSwitchLabel: 'Language',
    iconAlt: 'ProxyDownloadManager app icon',
    heroTitle: 'Pick a proxy for every single download',
    heroSubtitle: 'A pure Rust + CPUI native CPU-rendered desktop download manager. No WebView, no Electron — a ~7 MB portable binary built for per-task proxy routing and high-throughput Range downloads.',
    downloadLatest: 'Download latest release',
    downloadFor: (osName) => `Download for ${osName}`,
    allPlatforms: 'All platforms & extensions',
    viewReleases: 'Releases',
    releaseFallbackNote: 'Portable executables with no installer: Windows single .exe, macOS .app.zip, Linux .tar.gz.',
    releaseLoadedNote: (tag, dateStr) => `Latest release ${tag}${dateStr ? ` · published ${dateStr}` : ''} · Portable binaries with one-click in-app self-update.`,
    factBinaryLabel: 'Binary size',
    factEngineLabel: 'UI renderer',
    factProxyLabel: 'Proxy protocols',
    factConnLabel: 'Connections',
    screensTablistLabel: 'Application screens',
    tabMain: 'Main Window',
    tabNew: 'New Download',
    tabDetails: 'Download Details',
    tabSettings: 'Settings & Proxies',
    clickToZoom: 'Click any screenshot to inspect full size',
    zoomMain: 'Inspect Main Window screenshot full size',
    zoomNew: 'Inspect New Download screenshot full size',
    zoomDetails: 'Inspect Download Details screenshot full size',
    zoomSettings: 'Inspect Settings screenshot full size',
    altMain: 'ProxyDownloadManager main window in Winc Day light aesthetic showing download queue, per-task proxy column, speeds, filters, and status bar',
    altNew: 'ProxyDownloadManager new download window showing live URL probe, file size, Range resume status, proxy and connection pickers, and editable headers',
    altDetails: 'ProxyDownloadManager download details window showing overall progress, 8 per-connection progress bars, native file icon, and live proxy/speed controls',
    altSettings: 'ProxyDownloadManager settings window with Winc two-column sidebar and grouped cards for download directory, threads, retries, and proxy profiles',
    captionMain: 'Borderless Winc Day island window with segmented filter tabs, per-task proxy column, global speed limiter, and live bottom status bar.',
    captionNew: 'Async URL probing displays size, MIME type, Range support, and resolved redirect URL with per-task proxy, connections, and editable request headers.',
    captionDetails: 'Compact horizontal details view showing live status, speed, proxy, and per-connection segment bars — switch proxy, connections, or limit mid-download.',
    captionSettings: 'Two-column Winc settings with grouped key-value cards for save path, default threads, concurrent task cap, retries, HTTP/SOCKS5 proxies, and app behavior.',
    capTitle: 'Engineered for daily speed',
    capSubtitle: 'The headless pdm-core download engine and native pdm-app UI are cleanly separated in a single pure Rust workspace.',
    capProxyTitle: 'Per-download Proxy Routing',
    capProxyDesc: 'Route each task directly or through any configured HTTP / SOCKS5 proxy (with credentials). Direct mode explicitly blocks inherited env proxies, and 3s probe timeouts auto-fallback to your default proxy.',
    capRangeTitle: 'Multi-threaded Range & Work Stealing',
    capRangeDesc: '1–64 connections or throughput-adaptive Auto with SpanLease in-flight tail stealing (1 MiB granularity) to eliminate straggler chunks, backed by a crash-safe ProgressLedger.',
    capHlsTitle: 'HLS Streaming & Merge',
    capHlsDesc: 'Resolves unencrypted m3u8 master and media playlists with quality variant selection, fMP4 (#EXT-X-MAP) support, and an 8-way sliding-window pipeline merged into playable .mp4 or .ts.',
    capExtTitle: 'Embedded Browser Extensions',
    capExtDesc: 'Chrome / Edge / Firefox (MV3) extensions are compiled directly into the executable and auto-synced to app data on launch. Captures real headers and DOM media via local ws://127.0.0.1:18999.',
    capUpdateTitle: 'Winc Auto-Update (Direct or Proxy)',
    capUpdateDesc: 'Silently checks for updates and shows a subtle status-bar pill. Click to download via Direct or any configured proxy with an inline progress ring, then swap and relaunch in one click.',
    capNativeTitle: 'Native CPUI Speed (~7 MB)',
    capNativeDesc: 'Rendered directly on CPU via CPUI 0.5 with zero WebView2, Electron, or GPU context overhead. Instant cold start, system tray, global shortcut, and native OS file icons.',
    dlTitle: 'Portable Downloads',
    dlSubtitle: 'Zero-installer executables fetched live from GitHub Releases.',
    dlTableCaption: 'Portable executables and browser extension packages by platform',
    colPlatform: 'Platform',
    colArtifact: 'Package',
    colSize: 'Size',
    colAction: 'Download',
    artWin: 'Single portable .exe (extensions embedded)',
    artMacArm: 'Portable .app.zip (aarch64)',
    artMacX64: 'Portable .app.zip (x86_64)',
    artLinux: 'Portable .tar.gz (binary + extensions/)',
    rowEdgeStore: 'Microsoft Edge Add-ons',
    artEdgeStore: 'Official store one-click install with automatic updates (Recommended)',
    edgeStoreBtn: 'Open Store',
    rowExtensions: 'Standalone Extensions',
    artExt: 'Chrome / Edge / Firefox .zip (already built into the app)',
    dlBtn: 'Download',
    extTip: 'Edge users can install directly from Microsoft Edge Add-ons with automatic updates. Chrome, Edge, and Firefox extensions are also embedded in the desktop binary via "Browsers -> Open Extensions Folder".',
    footerChangelog: 'Changelog',
    footerPrivacy: 'Privacy Policy',
    closeLabel: 'Close',
  },
};

let currentLang = detectInitialLang();
let latestRelease = null;
let currentLightboxShot = 'main';
let detectedMacArch = 'arm';

function detectInitialLang() {
  const param = new URLSearchParams(window.location.search).get('lang');
  if (param === 'en' || param === 'zh') return param;
  try {
    const saved = localStorage.getItem('pdm-site-lang');
    if (saved === 'en' || saved === 'zh') return saved;
  } catch {
    // Storage unavailable in private contexts; fall through to browser locale.
  }
  return (navigator.language || '').toLowerCase().startsWith('zh') ? 'zh' : 'en';
}

function detectPlatformKey() {
  const ua = (navigator.userAgent || '').toLowerCase();
  const platform = (navigator.userAgentData?.platform || navigator.platform || '').toLowerCase();
  if (
    navigator.userAgentData?.mobile ||
    /android|iphone|ipad|ipod|mobile/.test(ua) ||
    (platform.includes('mac') && (navigator.maxTouchPoints || 0) > 1)
  ) {
    return null;
  }
  if (platform.includes('win') || ua.includes('windows')) return 'win';
  if (platform.includes('mac') || ua.includes('mac os')) {
    return detectedMacArch === 'x86' ? 'mac-x64' : 'mac-arm';
  }
  if (platform.includes('linux') || ua.includes('linux')) return 'linux';
  return null;
}

async function refinePlatformArch() {
  if (typeof navigator.userAgentData?.getHighEntropyValues !== 'function') return;
  try {
    const hints = await navigator.userAgentData.getHighEntropyValues(['architecture']);
    if (hints.architecture === 'x86') {
      detectedMacArch = 'x86';
      renderReleaseBindings();
    }
  } catch {
    // Ignore denied client hints; default macOS recommendation stays Apple Silicon.
  }
}

const OS_LABELS = {
  win: 'Windows',
  'mac-arm': 'macOS (Apple Silicon)',
  'mac-x64': 'macOS (Intel)',
  linux: 'Linux',
};

function formatBytes(bytes) {
  if (!Number.isFinite(bytes) || bytes <= 0) return '—';
  const mb = bytes / (1024 * 1024);
  if (mb >= 1) return `${mb.toFixed(1)} MB`;
  return `${Math.round(bytes / 1024)} KB`;
}

function safeDownloadUrl(url) {
  if (typeof url !== 'string') return null;
  try {
    const parsed = new URL(url);
    if (
      parsed.origin === ALLOWED_DOWNLOAD_ORIGIN &&
      parsed.pathname.startsWith(ALLOWED_DOWNLOAD_PATH_PREFIX)
    ) {
      return parsed.href;
    }
  } catch {
    return null;
  }
  return null;
}

const RELEASE_CACHE_KEY = 'pdm-site-latest-release';
const RELEASE_CACHE_TTL_MS = 5 * 60 * 1000;
const ASSET_KEYS = ['win', 'mac-arm', 'mac-x64', 'linux', 'ext-chrome', 'ext-edge', 'ext-firefox'];

const DOM = {
  metaDesc: document.querySelector('meta[name="description"]'),
  i18nNodes: Array.from(document.querySelectorAll('[data-i18n]')),
  ariaLabelNodes: Array.from(document.querySelectorAll('[data-i18n-aria-label]')),
  altNodes: Array.from(document.querySelectorAll('[data-i18n-alt]')),
  langBtns: Array.from(document.querySelectorAll('.lang-btn')),
  primaryBtn: document.getElementById('primary-download-btn'),
  primaryLabel: document.getElementById('primary-download-label'),
  primaryMeta: document.getElementById('primary-download-meta'),
  statusEl: document.getElementById('release-status'),
  headerVer: document.getElementById('header-version'),
  tagLabel: document.getElementById('release-tag-label'),
  dateLabel: document.getElementById('release-date-label'),
  extSizeCell: document.querySelector('[data-asset-size="ext"]'),
  assetLinks: Object.fromEntries(
    ASSET_KEYS.map((key) => [key, document.querySelector(`[data-asset-link="${key}"]`)])
  ),
  assetSizes: Object.fromEntries(
    ASSET_KEYS.map((key) => [key, document.querySelector(`[data-asset-size="${key}"]`)])
  ),
  lightboxTitle: document.getElementById('lightbox-title'),
  lightboxImg: document.getElementById('lightbox-img'),
  lightboxCaption: document.getElementById('lightbox-caption'),
};

function applyLanguage(lang) {
  currentLang = lang === 'en' ? 'en' : 'zh';
  const dict = I18N[currentLang];

  document.documentElement.lang = dict.htmlLang;
  document.title = dict.pageTitle;
  if (DOM.metaDesc) DOM.metaDesc.setAttribute('content', dict.pageDesc);

  for (const el of DOM.i18nNodes) {
    const key = el.dataset.i18n;
    if (typeof dict[key] === 'string') {
      el.textContent = dict[key];
    }
  }

  for (const el of DOM.ariaLabelNodes) {
    const key = el.dataset.i18nAriaLabel;
    if (typeof dict[key] === 'string') {
      el.setAttribute('aria-label', dict[key]);
    }
  }

  for (const el of DOM.altNodes) {
    const key = el.dataset.i18nAlt;
    if (typeof dict[key] === 'string') {
      el.setAttribute('alt', dict[key]);
    }
  }

  for (const btn of DOM.langBtns) {
    btn.setAttribute('aria-pressed', String(btn.dataset.lang === currentLang));
  }

  renderReleaseBindings();
  updateLightboxText();

  try {
    localStorage.setItem('pdm-site-lang', currentLang);
  } catch {
    // Ignore storage errors.
  }
}

function matchAssets(assets) {
  const map = {};
  for (const asset of assets) {
    const name = String(asset.name || '').toLowerCase();
    const url = safeDownloadUrl(asset.browser_download_url);
    if (!url) continue;
    const entry = { name: asset.name, url, size: asset.size };

    if (name === 'proxydm.exe' || name.endsWith('-windows-x64.exe')) {
      map.win = entry;
    } else if (!map.win && name.endsWith('.exe')) {
      map.win = entry;
    } else if (name.includes('macos-aarch64') && name.endsWith('.app.zip')) {
      map['mac-arm'] = entry;
    } else if (name.includes('macos-x86_64') && name.endsWith('.app.zip')) {
      map['mac-x64'] = entry;
    } else if (name.includes('linux') && name.endsWith('.tar.gz')) {
      map.linux = entry;
    } else if (name.includes('extension-chrome') && name.endsWith('.zip')) {
      map['ext-chrome'] = entry;
    } else if (name.includes('extension-edge') && name.endsWith('.zip')) {
      map['ext-edge'] = entry;
    } else if (name.includes('extension-firefox') && name.endsWith('.zip')) {
      map['ext-firefox'] = entry;
    }
  }
  return map;
}

function renderReleaseBindings() {
  const dict = I18N[currentLang];
  const { primaryBtn, primaryLabel, primaryMeta, statusEl, headerVer, tagLabel, dateLabel } = DOM;
  if (!primaryBtn || !primaryLabel || !primaryMeta || !statusEl || !headerVer || !tagLabel || !dateLabel) {
    return;
  }

  if (!latestRelease) {
    primaryBtn.href = RELEASES_PAGE;
    primaryLabel.textContent = dict.downloadLatest;
    primaryMeta.textContent = '';
    statusEl.textContent = dict.releaseFallbackNote;
    return;
  }

  const { tag, dateStr, assets } = latestRelease;
  headerVer.textContent = tag;
  tagLabel.textContent = tag;
  dateLabel.textContent = dateStr;
  statusEl.textContent = dict.releaseLoadedNote(tag, dateStr);

  const detectedOs = detectPlatformKey();
  const preferredAsset = detectedOs ? assets[detectedOs] : null;
  if (preferredAsset) {
    primaryBtn.href = preferredAsset.url;
    primaryLabel.textContent = dict.downloadFor(OS_LABELS[detectedOs]);
    primaryMeta.textContent = `${tag} · ${formatBytes(preferredAsset.size)}`;
  } else {
    primaryBtn.href = RELEASES_PAGE;
    primaryLabel.textContent = `${dict.downloadLatest} ${tag}`;
    primaryMeta.textContent = '';
  }

  for (const key of ASSET_KEYS) {
    const link = DOM.assetLinks[key];
    const sizeCell = DOM.assetSizes[key];
    const asset = assets[key];
    if (link) {
      link.href = asset ? asset.url : RELEASES_PAGE;
    }
    if (sizeCell) {
      sizeCell.textContent = asset ? formatBytes(asset.size) : '—';
    }
  }

  if (DOM.extSizeCell) {
    const sampleExt = assets['ext-chrome'] || assets['ext-edge'] || assets['ext-firefox'];
    DOM.extSizeCell.textContent = sampleExt ? formatBytes(sampleExt.size) : '—';
  }
}

function readCachedRelease() {
  try {
    const raw = sessionStorage.getItem(RELEASE_CACHE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed.savedAt !== 'number' || Date.now() - parsed.savedAt > RELEASE_CACHE_TTL_MS) {
      return null;
    }
    if (typeof parsed.tag !== 'string' || !parsed.tag || !parsed.assets || typeof parsed.assets !== 'object') {
      return null;
    }
    const assets = {};
    for (const [key, entry] of Object.entries(parsed.assets)) {
      const safeUrl = safeDownloadUrl(entry?.url);
      if (safeUrl) {
        assets[key] = { name: String(entry.name || ''), url: safeUrl, size: Number(entry.size || 0) };
      }
    }
    return { tag: parsed.tag, dateStr: String(parsed.dateStr || ''), assets };
  } catch {
    return null;
  }
}

function writeCachedRelease(release) {
  try {
    sessionStorage.setItem(RELEASE_CACHE_KEY, JSON.stringify({ ...release, savedAt: Date.now() }));
  } catch {
    // Ignore private-mode storage errors.
  }
}

async function fetchLatestRelease() {
  const cached = readCachedRelease();
  if (cached) {
    latestRelease = cached;
    renderReleaseBindings();
    return;
  }

  let controller = null;
  let timeoutId = null;
  try {
    let signal;
    if (typeof AbortSignal !== 'undefined' && typeof AbortSignal.timeout === 'function') {
      signal = AbortSignal.timeout(8000);
    } else if (typeof AbortController !== 'undefined') {
      controller = new AbortController();
      signal = controller.signal;
      timeoutId = setTimeout(() => controller.abort(), 8000);
    }
    const resp = await fetch(RELEASES_API, {
      headers: { Accept: 'application/vnd.github+json' },
      signal,
    });
    if (!resp.ok) return;
    const data = await resp.json();
    const tag = typeof data.tag_name === 'string' && data.tag_name ? data.tag_name : null;
    if (!tag) return;
    const dateStr = typeof data.published_at === 'string' ? data.published_at.slice(0, 10) : '';
    const assets = Array.isArray(data.assets) ? matchAssets(data.assets) : {};
    latestRelease = { tag, dateStr, assets };
    writeCachedRelease(latestRelease);
    renderReleaseBindings();
  } catch {
    // Offline or GitHub API rate-limited: fallback links already point to Releases.
  } finally {
    if (timeoutId !== null) clearTimeout(timeoutId);
  }
}

function initTabs() {
  const tablist = document.querySelector('.tablist');
  if (!tablist) return;
  const tabs = Array.from(tablist.querySelectorAll('[role="tab"]'));
  const panels = tabs.map((tab) => document.getElementById(tab.dataset.panel)).filter(Boolean);
  const hasNativeFocusgroup = Object.hasOwn(HTMLElement.prototype, 'focusGroup');

  function activateTab(nextTab, { focus = false } = {}) {
    if (nextTab.getAttribute('aria-selected') === 'true') {
      if (focus) nextTab.focus();
      return;
    }
    for (const tab of tabs) {
      const selected = tab === nextTab;
      tab.setAttribute('aria-selected', String(selected));
      tab.toggleAttribute('focusgroupstart', selected);
      if (!hasNativeFocusgroup) {
        tab.tabIndex = selected ? 0 : -1;
      }
      const panel = document.getElementById(tab.dataset.panel);
      if (panel) {
        if (selected) {
          panel.removeAttribute('hidden');
        } else {
          panel.setAttribute('hidden', 'until-found');
        }
      }
    }
    nextTab.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    if (focus) nextTab.focus();
  }

  // Ensure initial roving tabindex for browsers without native focusgroup
  if (!hasNativeFocusgroup) {
    const initial = tabs.find((t) => t.getAttribute('aria-selected') === 'true') || tabs[0];
    for (const tab of tabs) {
      tab.tabIndex = tab === initial ? 0 : -1;
    }
  }

  for (const tab of tabs) {
    tab.addEventListener('click', () => activateTab(tab));

    // Selection follows focus when arrowing via native focusgroup
    tab.addEventListener('focus', () => {
      if (tab.getAttribute('aria-selected') !== 'true') {
        activateTab(tab);
      }
    });

    // Keyboard navigation fallback for browsers without native focusgroup
    tab.addEventListener('keydown', (e) => {
      if (hasNativeFocusgroup) return;
      const idx = tabs.indexOf(tab);
      let targetIdx = null;
      if (e.key === 'ArrowRight') targetIdx = (idx + 1) % tabs.length;
      else if (e.key === 'ArrowLeft') targetIdx = (idx - 1 + tabs.length) % tabs.length;
      else if (e.key === 'Home') targetIdx = 0;
      else if (e.key === 'End') targetIdx = tabs.length - 1;
      if (targetIdx !== null) {
        e.preventDefault();
        activateTab(tabs[targetIdx], { focus: true });
      }
    });
  }

  // Sync tab selection if browser find-in-page reveals a hidden="until-found" panel
  for (const panel of panels) {
    panel.addEventListener('beforematch', () => {
      const owner = tabs.find((t) => t.dataset.panel === panel.id);
      if (owner) activateTab(owner);
    });
  }
}

function updateLightboxText() {
  const shot = SHOTS[currentLightboxShot];
  if (!shot) return;
  const dict = I18N[currentLang];
  const { lightboxTitle: titleEl, lightboxImg: imgEl, lightboxCaption: captionEl } = DOM;
  if (titleEl) titleEl.textContent = dict[shot.titleKey];
  if (imgEl) {
    if (imgEl.getAttribute('src') !== shot.src) imgEl.src = shot.src;
    imgEl.width = shot.width;
    imgEl.height = shot.height;
    imgEl.alt = dict[shot.altKey];
  }
  if (captionEl) captionEl.textContent = dict[shot.captionKey];
}

function initLightbox() {
  const dialog = document.getElementById('lightbox');
  if (!dialog) return;

  for (const trigger of document.querySelectorAll('.screen-trigger')) {
    trigger.addEventListener('click', () => {
      const shotKey = trigger.dataset.shot;
      if (!SHOTS[shotKey]) return;
      currentLightboxShot = shotKey;
      updateLightboxText();
      dialog.showModal();
    });
  }

  dialog.addEventListener('close', () => {
    dialog.returnValue = '';
  });

  // Fallback for browsers without native <dialog closedby="any"> (e.g. Safari)
  if (!('closedBy' in HTMLDialogElement.prototype)) {
    const isOutside = (e) => {
      const r = dialog.getBoundingClientRect();
      return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
    };
    let pressedOutside = false;
    dialog.addEventListener('pointerdown', (e) => {
      pressedOutside = isOutside(e);
    });
    dialog.addEventListener('pointerup', (e) => {
      if (pressedOutside && isOutside(e)) {
        dialog.close();
      }
      pressedOutside = false;
    });
  }
}

function initLangSwitch() {
  for (const btn of DOM.langBtns) {
    btn.addEventListener('click', () => {
      const nextLang = btn.dataset.lang;
      if (nextLang && nextLang !== currentLang) {
        applyLanguage(nextLang);
      }
    });
  }
}

initLangSwitch();
initTabs();
initLightbox();
applyLanguage(currentLang);
refinePlatformArch();
fetchLatestRelease();
