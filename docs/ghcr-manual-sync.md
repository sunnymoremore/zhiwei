# GHCR 手动同步（GitHub Actions 额度用尽时的替代路径）

GH Actions 发版流程见 `.github/workflows/release.yml`（resolve → amd64 → arm64 → manifest 合并）。
当 Actions 额度用尽时，可在本机交叉编译 + NAS 上 buildx 构建推送，产物结构与 CI 一致。
本文为 2026-12-22 实际执行 `1.2.0-snapshot` 同步的完整记录，细节已验证可行。

## 前置条件

- 本机：rustup（toolchain `/tmp/rustup-zw`）、zig cc 交叉工具链、构建脚本 `/tmp/build_amd64.sh`
  （`CARGO_TARGET_DIR=/tmp/x86-target`）与 `/tmp/build_arm64.sh`（`/tmp/aarch64-target`）。
  注意：Cargo.toml 新增依赖/特性后需 `CARGO_HOME=/tmp/cargo-zw cargo fetch` 预取，
  否则脚本的 `--offline` 会解析失败。
- NAS（fnOS）：docker 28+、buildx、**qemu binfmt 已注册**（`/proc/sys/fs/binfmt_misc/` 有
  `qemu-aarch64`，arm64 构建中 `apk add` 等 RUN 步骤走模拟，可行）。
- GitHub PAT：`write:packages`。CI 中为 secret `GHCR_TOKEN`；手动时用交接文档里的 `ghp_` token。
- GHCR 推送直连可达（NAS dockerd 的 no-proxy 已含 ghcr.io，不经代理）；
  **Docker Hub 直连不可达**——dockerd 配了镜像加速，但 buildx 的 docker-container
  builder 不继承 dockerd 的 `registry-mirrors`，必须单独配置（见下）。

## 步骤

1. **编译双架构二进制**（静态 musl）：

   ```bash
   bash /tmp/build_amd64.sh    # /tmp/x86-target/x86_64-unknown-linux-musl/release/zhiwei-control
   bash /tmp/build_arm64.sh    # /tmp/aarch64-target/aarch64-unknown-linux-musl/release/zhiwei-control
   ```

2. **上传构建材料**（前端 dist 先本地构建，**排除 editor/**——编辑器 564MB 是运行时插件，
   不进面板镜像；NAS 上 panel-rs-build/web-dist 也要保持无 editor）：

   ```bash
   rsync -az --delete --exclude 'editor/' ~/app/ui/dist/ agent@NAS:/vol3/1000/app/wechat/panel-rs-build/web-dist/
   scp /tmp/x86-target/x86_64-unknown-linux-musl/release/zhiwei-control   agent@NAS:/vol3/1000/app/wechat/panel-rs-build/zhiwei-control.amd64
   scp /tmp/aarch64-target/aarch64-unknown-linux-musl/release/zhiwei-control agent@NAS:/vol3/1000/app/wechat/panel-rs-build/zhiwei-control.arm64
   ```

3. **GHCR 登录（sudo 陷阱）**：`echo pass | sudo -S docker login --password-stdin` 会失败——
   sudo 的 `-S` 把 stdin 里的 token 当 sudo 密码吃掉了。先 `scp` token 文件到 NAS
   `/tmp/.ghcr_tk`，再：

   ```bash
   sudo sh -c 'docker login ghcr.io -u sunnymoremore --password-stdin < /tmp/.ghcr_tk && rm -f /tmp/.ghcr_tk'
   ```

4. **带镜像加速的 builder**（一次性；本机已有 `moby/buildkit:buildx-stable-1` 镜像，create 不会
   外网拉取）：

   ```bash
   cat > /tmp/buildkitd-ghcr.toml << 'EOF'
   [registry."docker.io"]
   mirrors = ["docker.1ms.run", "docker.1panel.live", "hub.rat.dev"]
   EOF
   docker buildx create --name zwghcr --driver docker-container --config /tmp/buildkitd-ghcr.toml
   docker buildx inspect zwghcr --bootstrap   # Status: running 即可
   ```

5. **双架构构建推送**（`Dockerfile.prebuilt` 只认 `zhiwei-control` 固定名，逐架构 cp 覆盖；
   alpine 基础镜像经 mirror 拉取）：

   ```bash
   V=1.2.0-snapshot
   cd /vol3/1000/app/wechat/panel-rs-build
   for arch in amd64 arm64; do
     cp zhiwei-control.$arch zhiwei-control
     docker buildx build --builder zwghcr --platform linux/$arch \
       --build-arg APP_VERSION=$V -f Dockerfile.prebuilt \
       -t ghcr.io/sunnymoremore/zhiwei-panel:$V-$arch --push .
   done
   docker buildx imagetools create -t ghcr.io/sunnymoremore/zhiwei-panel:$V \
     ghcr.io/sunnymoremore/zhiwei-panel:$V-amd64 ghcr.io/sunnymoremore/zhiwei-panel:$V-arm64
   docker buildx imagetools inspect ghcr.io/sunnymoremore/zhiwei-panel:$V   # 应列出 amd64+arm64
   ```

6. **冒烟验证**：

   ```bash
   docker pull -q ghcr.io/sunnymoremore/zhiwei-panel:$V-amd64
   docker run --rm --entrypoint /bin/sh ghcr.io/sunnymoremore/zhiwei-panel:$V-amd64 \
     -c 'echo $APP_VERSION; ls /app/web-dist | wc -l'
   ```

## 注意

- 快照版（如 `1.2.0-snapshot`）**不要**更新 `latest`、不要打 git tag——`latest` 与 `v*` tag
  专属正式发版（CI 路径），否则面板「有新版本」检查会对快照误报。
- 每次同步前先把 CHANGELOG.md / docs/ 的改动提交推送，保证镜像内容与文档一致。
- 推送产物含 buildx provenance attestation（`unknown/unknown` 平台条目），属正常 OCI 规范内容。
- GH Actions 额度恢复后，正式发版仍走 CI（tag 推送自动构建）。
