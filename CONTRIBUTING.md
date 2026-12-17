# 参与开发

本仓库是私有部署项目，开源托管在 GitHub，CI 与发布由 GitHub Actions（`.github/workflows/ci.yml`、`release.yml`）执行。本文说明本地开发环境、代码规范与提交/发版约定。产品功能与部署请见 [README.md](README.md)（用户文档主体），截图资源在 [guides/img/](guides/img/)。

## 目录结构

```
app/control-rs  Rust（axum + bollard）面板后端——唯一后端实现（Node 版已于 2026-12 移除，历史见 git）
  src/            按域拆分的路由（routes_*.rs）、鉴权、Docker 编排、调度器、看护
  Dockerfile      生产镜像（Rust 二进制 + ui/dist 静态前端，多架构原生构建）
  Dockerfile.prebuilt  本机 zigbuild 交叉编译产物在 NAS 轻量打包（灰度/应急通道）
app/ui        React + Vite 面板前端（api-schema.gen.ts 由 OpenAPI 生成，勿手改）
guest/        应用镜像（KasmVNC 基底 + 微信 / QQ / Chromium）
kit/gate/  发布门禁脚本（镜像探针、面板端到端）
guides/img/       README 用的界面截图资源（用户文档正文在 README.md）
```

数据层是 `registry.json`（原子写 + 0600）。OpenAPI 文档由 `zhiwei-control --dump-openapi` 离线导出，供前端类型生成与 CI 漂移检查。

## 本地开发

```bash
# 后端（需能访问 Docker socket）
cd app/control-rs && cargo run                    # 默认监听 8080（ZW_RS_BIND 可改）

# 前端（另开终端，/api 与 /remote 代理到 localhost:8080）
cd app/ui && npm install && npm run dev

# 生成类型化 API 客户端（server 侧改了路由后重跑）
cd app/control-rs && cargo run -- --dump-openapi > ../ui/openapi.json
cd app/ui && npx openapi-typescript openapi.json -o src/api-schema.gen.ts
```

> `app/ui/src/api-schema.gen.ts` 是生成文件，不要手改；改 API 形状请改 server 路由后重新生成。

## 测试与规范

```bash
npm run lint                    # 仓库根：Biome lint + 格式检查（CI 同款）
npm run lint:fix                # 自动修复可修复项
cd app/control-rs && cargo test --locked          # 后端单测 + 集成测
cd app/ui && npm test && npm run build            # 前端单测 + 生产构建
```

- 规范由仓库根 `biome.jsonc` 统一配置。**错误会让 CI 失败，警告不会**；被降为警告的是已登记的存量债务（`any`、可访问性、Hook 依赖等），配置里逐条写了原因，新代码不要再引入。
- 后端新增路由请同步 `main.rs` 路由表与 `openapi.rs` 路由表，并在 `main.rs` 的 integration_tests 里补 `oneshot` 测试（鉴权门 + 行为断言）；CI 的 OpenAPI 漂移检查会校验前端类型是否重新生成。
- 前端新增轮询用统一的 `usePolling`（页面隐藏时自动暂停）；弹窗用统一 Modal 外壳（ESC / 焦点管理）。

## 提交与发版

- 提交信息格式：`<模块> <简述>：细节`，如 `P2 依赖升级：Vite 7 + React 19`、`修复 xxx：根因与修法`。中文、祈使、说明意图，不写「update/fix」这类无信息量的词。
- 发版固定套路：
  1. 改根 `VERSION` → commit → 推 main → `git tag vX.Y.Z` → 推 tag。
  2. GitHub Actions（`release.yml`）自动构建 `zhiwei-panel:<版本>` 并推 GHCR；实例脚本本轮若有改动则同步打 `zhiwei-wechat:<版本>` tag，无改动复用旧 digest。
  3. 部署机上备份 `.env`、更新 `ZW_VERSION`，compose 只重建 panel；线上验证版本接口与各应用容器状态。
- 每次对外可见的版本变更记入 [CHANGELOG.md](CHANGELOG.md)。

## 注意事项

- 外部直接改 `./zw-data/registry.json`（面板主存储）后必须重启面板容器才生效（账号表缓存在内存）。
- 面板挂载 `docker.sock`，等同宿主 root；不要把面板裸暴露公网，详见 [README 安全加固](README.md#安全加固可选)。
