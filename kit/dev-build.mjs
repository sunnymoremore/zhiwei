#!/usr/bin/env node
// 本地构建面板与应用镜像（Node 版，替代旧 dev-build.sh；与主工程 TS/Node 工具链统一、跨平台、可 --dry-run 自检）。
// 标签规则与 docker-compose.yml 一致，产物落本机镜像库，构建完直接 `docker compose up -d`（compose 默认 pull_policy=missing）。
//
//   node kit/dev-build.mjs                     # 本机架构，标签 latest
//   node kit/dev-build.mjs --panel-only        # 只构建面板（改动只在 app/ 时省一半时间）
//   node kit/dev-build.mjs --app-only          # 只构建应用镜像
//   node kit/dev-build.mjs --dry-run           # 只打印将执行的 docker 命令，不真正构建（自检/CI 用）
//   ZW_VERSION=v1.0.0 node kit/dev-build.mjs   # 指定版本（需与 .env 里的一致）
import { spawnSync } from 'node:child_process';
import { readFileSync, existsSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = dirname(dirname(fileURLToPath(import.meta.url)));
const DRY = process.argv.includes('--dry-run');

// —— 构建目标开关：默认两者都建；--panel-only / --app-only 互斥 ——
let doPanel = true;
let doApp = true;
for (const arg of process.argv.slice(2)) {
  if (arg === '--dry-run') continue;
  if (arg === '--panel-only') { doPanel = true; doApp = false; }
  else if (arg === '--app-only') { doPanel = false; doApp = true; }
  else { console.error(`未知参数：${arg}（支持 --panel-only / --app-only / --dry-run）`); process.exit(2); }
}
if (!doPanel && !doApp) { console.error('面板与应用都被关掉了，无事可做'); process.exit(2); }

// 前缀必须与 compose 一致，否则 compose 找不到本地镜像、静默去拉官方版（等于白构建）。
// 容忍 `export `、行尾 `# 注释` 与包裹引号。
function imagePrefix() {
  if (process.env.ZW_IMAGE_PREFIX) return process.env.ZW_IMAGE_PREFIX;
  const envPath = join(ROOT, '.env');
  if (existsSync(envPath)) {
    for (const line of readFileSync(envPath, 'utf8').split('\n')) {
      const m = /^\s*(?:export\s+)?ZW_IMAGE_PREFIX=(.*)$/.exec(line);
      if (!m) continue;
      let v = m[1].split('#')[0].trim();
      v = v.replace(/^"(.*)"$/, '$1').replace(/^'(.*)'$/, '$1');
      if (v) return v;
    }
  }
  return `docker.io/${process.env.ZW_IMAGE_OWNER || 'sunnymoremore'}`;
}

// 正式版本用它当 tag 并烤进面板；本地开发版用 dev-<短SHA>，「关于」页据此标成开发版且不弹「有新版」红点。
function buildVersion() {
  if (process.env.ZW_VERSION) return process.env.ZW_VERSION;
  const r = spawnSync('git', ['-C', ROOT, 'rev-parse', '--short', 'HEAD'], { encoding: 'utf8' });
  return `dev-${r.status === 0 ? r.stdout.trim() : 'local'}`;
}

const TAG = process.env.ZW_VERSION || 'latest';
const PREFIX = imagePrefix();
const VER = buildVersion();
const PANEL_IMAGE = `${PREFIX}/zhiwei-panel:${TAG}`;
const APP_IMAGE = `${PREFIX}/zhiwei-wechat:${TAG}`;

// 关掉 provenance/SBOM：否则产出带 attestation 的 manifest list，Docker 29 + containerd 下 dockerode 按 :tag
// 解析仍指向旧镜像，重建应用还是老的。
function buildImage(target, tag, version) {
  const args = ['build', '--provenance=false', '--sbom=false'];
  if (version) args.push('--build-arg', `ZW_VERSION=${version}`);
  args.push('-t', tag, join(ROOT, target));
  if (DRY) { console.log(`  [dry-run] docker ${args.join(' ')}`); return 0; }
  const r = spawnSync('docker', args, { stdio: 'inherit' });
  return r.status ?? 1;
}

function showImage(image) {
  // docker images 只收一个仓库参数，且本地 Docker Hub 镜像名省略 docker.io/。
  const ref = image.startsWith('docker.io/') ? image.slice('docker.io/'.length) : image;
  if (DRY) { console.log(`  [dry-run] docker images --filter reference=${ref}`); return; }
  spawnSync('docker', ['images', '--filter', `reference=${ref}`, '--format', '  {{.Repository}}:{{.Tag}}  {{.Size}}'], { stdio: 'inherit' });
}

// 单个镜像构建计时：全量构建曾耗时约 29 分钟，分开计时便于定位是面板还是应用拖慢本地自测。
function timed(label, fn) {
  const t0 = Date.now();
  const code = fn();
  if (code !== 0) { console.error(`✗ ${label} 构建失败（退出码 ${code}）`); process.exit(code); }
  console.log(`    ⏱  ${label} 用时 ${Math.round((Date.now() - t0) / 1000)}s`);
}

const start = Date.now();
if (doPanel) { console.log(`==> 构建面板镜像 ${PANEL_IMAGE} （版本号 ${VER}）`); timed('面板', () => buildImage('app', PANEL_IMAGE, VER)); }
if (doApp) { console.log('==> 构建应用镜像 ' + APP_IMAGE); timed('应用', () => buildImage('guest', APP_IMAGE, '')); }

console.log(`\n完成（总用时 ${Math.round((Date.now() - start) / 1000)}s）。本地镜像：`);
if (doPanel) showImage(PANEL_IMAGE);
if (doApp) showImage(APP_IMAGE);
if (!DRY) console.log(`\n下一步：docker compose up -d   （记得先把 .env 里 ZW_VERSION 设为 ${TAG}）`);
