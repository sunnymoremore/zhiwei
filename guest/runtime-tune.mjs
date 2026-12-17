#!/usr/bin/env node
// 构建期"运行期收敛"补丁（Node 版，替代旧 Dockerfile 内联 sed）。作用对象与断言逐字节等价于旧 sed：
//   1. svc-kasmvnc/run：Xvnc 命令行加 `-DLP_ClipTypes text/html`（只保留文本类，避免 KasmVNC 主动取大图
//      走 INCR 不收完导致桌面卡死；图片粘贴走面板自己的桥）；`-AlwaysShared`→`-NeverShared`（避免两条连接
//      并存时编码缓存泄漏）。断言注入到位、AlwaysShared 已消失。
//   2. openbox rc.xml：通配强制最大化规则后追加"无 WM_CLASS 普通窗口不最大化"豁免（小程序窗口被拉满屏
//      会按 rpx 等比放大）。断言豁免规则存在。
//   3. 断言 startwm.sh 仍带 on_stop_signal 优雅停机钩子（desktop-session.sh 覆盖后必须保留）。
// 任一条不满足即非零退出，让构建失败而非悄悄丢补丁。env 覆盖路径仅供宿主 dry-run 验证。
import { readFileSync, writeFileSync } from 'node:fs';

const RUN = process.env.ZW_RUN_FILE || '/etc/s6-overlay/s6-rc.d/svc-kasmvnc/run';
const RC = process.env.ZW_RC_FILE || '/etc/xdg/openbox/rc.xml';
const STARTWM = process.env.ZW_STARTWM_FILE || '/defaults/startwm.sh';

function must(cond, msg) {
  if (!cond) {
    console.error(`FATAL: ${msg}`);
    process.exit(1);
  }
}

const XVNC_ANCHOR = '/usr/local/bin/Xvnc $DISPLAY \\';
const XVNC_PATCHED = '/usr/local/bin/Xvnc $DISPLAY -DLP_ClipTypes text/html \\';
const RC_ANCHOR = '<application class="*"><maximized>yes</maximized></application>';
const RC_EXEMPT = '<application class="" type="normal"><maximized>no</maximized></application>';

// —— svc-kasmvnc/run ——
let run = readFileSync(RUN, 'utf8');
if (!run.includes('-DLP_ClipTypes')) {
  must(run.includes(XVNC_ANCHOR), '未找到 Xvnc 启动锚点行（上游 run 脚本结构变了）');
  run = run.replace(XVNC_ANCHOR, XVNC_PATCHED);
}
must(run.includes('-AlwaysShared'), '未找到 -AlwaysShared（上游 run 脚本结构变了）');
run = run.replace('-AlwaysShared', '-NeverShared');
must(run.includes(XVNC_PATCHED), 'DLP_ClipTypes 注入缺失');
must(run.includes('-NeverShared \\'), 'NeverShared 注入缺失');
must(!run.includes('-AlwaysShared'), 'AlwaysShared 未被替换');
writeFileSync(RUN, run);
console.error('  runtime-tune: svc-kasmvnc/run patched (DLP_ClipTypes + NeverShared)');

// —— openbox rc.xml ——
let rc = readFileSync(RC, 'utf8');
if (!rc.includes(RC_EXEMPT)) {
  must(rc.includes(RC_ANCHOR), '未找到 openbox 通配最大化锚点（rc.xml 结构变了）');
  rc = rc.replace(RC_ANCHOR, RC_ANCHOR + RC_EXEMPT);
}
must(rc.includes(RC_EXEMPT), 'openbox 无 WM_CLASS 豁免规则缺失');
writeFileSync(RC, rc);
console.error('  runtime-tune: rc.xml patched (no-maximize exempt)');

// —— startwm.sh 优雅停机钩子断言 ——
must(readFileSync(STARTWM, 'utf8').includes('on_stop_signal'), 'startwm.sh 缺少 on_stop_signal 钩子');
console.error('  runtime-tune: startwm on_stop_signal 钩子在位');
