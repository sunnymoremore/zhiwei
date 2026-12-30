#!/usr/bin/env bash
# ===== v1.3.0 集成脚本（31.81 上线后在仓库根目录执行）=====
# 用法：bash /tmp/zwgh/scripts/apply_130_integrate.sh
# 覆盖：暂存改动落仓（A 组 + B3）、B1 补丁片段合入 office_editor.rs、
#       B4 your-org/zhiwei 占位替换、B7 .gitea 代理 IP 改 secret、B6 check:css 基线刷新。
# 说明：脚本幂等，重复执行安全；执行后仍需人工跑全量测试与构建。
set -euo pipefail
REPO="${1:-$HOME/WorkBuddy/2026-11-19-15-35-38/zhiwei-github}"
cd "$REPO"
echo "== repo: $REPO ($(git rev-parse --short HEAD)) =="

# ---------- 0) 暂存改动落仓（若暂存目录存在）----------
if [ -d /tmp/zwgh ]; then
  echo "-- 0) 同步暂存文件 --"
  for f in \
    app/ui/src/pages/desktop/GithubQuickLogin.tsx \
    app/ui/src/client/api.ts \
    app/control-rs/src/main.rs \
    guest/zw-github-login.py \
    app/ui/src/__tests__/githubQuickLogin.test.tsx ; do
    cp "/tmp/zwgh/$f" "$f" && echo "  + $f"
  done
fi
if [ -d /tmp/zwwork ]; then
  for f in \
    app/ui/src/pages/desktop/FileViewPage.tsx \
    app/ui/src/pages/desktop/filePreviewUrl.ts \
    app/ui/src/pages/desktop/OfficeEditorEmbed.tsx \
    app/ui/src/pages/Workspace.tsx \
    app/ui/src/shell/appFilter.ts \
    app/ui/src/shell/HomeView.tsx \
    app/ui/src/shell/Sidebar.tsx \
    app/ui/src/styles/30-shell.css \
    app/ui/src/__tests__/appFilter.test.ts \
    app/ui/src/__tests__/fileEdit.test.ts \
    app/control-rs/src/remote_viewers.rs \
    app/control-rs/src/routes_desktop.rs \
    app/control-rs/src/pilot.rs ; do
    cp "/tmp/zwwork/$f" "$f" && echo "  + $f"
  done
fi
# 仓库侧遗留清理：旧测试文件改名残留 + 已删除组件
rm -f app/ui/src/__tests__/appFilter.test.tsx app/ui/src/shell/AppFilterSelect.tsx
echo "-- cleaned: appFilter.test.tsx / AppFilterSelect.tsx --"

# ---------- 1) B1: office_editor.rs 补丁片段（由后续 python 步骤精确插入，此处仅校验片段存在）----------
if [ -f /tmp/zwgh/app/control-rs/src/office_editor_patch_snippet.rs ]; then
  echo "-- B1: 片段已上传 /tmp/zwgh/app/control-rs/src/office_editor_patch_snippet.rs，由 patch_office_editor.py 精确合入 --"
else
  echo "-- B1: 警告 片段缺失 --"
fi

# ---------- 2) B4: your-org/zhiwei 占位替换 ----------
echo "-- B4: your-org/zhiwei 占位 --"
grep -rl "your-org/zhiwei" --include="*.md" --include="*.ts" --include="*.tsx" . 2>/dev/null | while read -r f; do
  sed -i 's|your-org/zhiwei|sunnymoremore/zhiwei|g' "$f"
  echo "  ~ $f"
done
grep -rn "your-org/zhiwei" --include="*.md" --include="*.ts" --include="*.tsx" . 2>/dev/null | head -3 || echo "  (全部替换完成)"

# ---------- 3) B7: .gitea/.github 工作流内网代理 IP → secret ----------
echo "-- B7: 内网代理 IP 清理 --"
for d in .gitea/workflows .github/workflows runtime; do
  [ -d "$d" ] || continue
  grep -rln "192.168.31.150" "$d" 2>/dev/null | while read -r f; do
    sed -i 's|192\.168\.31\.150:7893|${BUILD_HTTP_PROXY}|g; s|192\.168\.31\.150|${BUILD_HTTP_PROXY}|g' "$f"
    echo "  ~ $f"
  done
done
grep -rn "192.168.31.150" . --include="*.yml" --include="*.yaml" --include="Dockerfile*" 2>/dev/null | head -3 || echo "  (已清理)"

# ---------- 4) B6: check:css 基线刷新 ----------
echo "-- B6: check:css 基线刷新 --"
cd app/ui && export PATH="$HOME/.nvm/versions/node/v24.16.0/bin:$PATH"
node scripts/check-css-tokens.mjs --update && echo "  基线已刷新" || echo "  刷新失败，请人工检查"

echo "== 集成脚本执行完毕；下一步：tsc / vitest / cargo test / vite build =="
