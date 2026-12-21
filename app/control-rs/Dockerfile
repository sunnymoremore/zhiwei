# 知微面板镜像（Rust）——唯一后端实现（Node 已于 2026-12 移除，历史见 git）。
# 多架构：CI 在 amd64 / arm64 原生 runner 各构建一次，无需交叉工具链。
# 构建上下文 = 仓库的 app/ 目录：
#   docker buildx build -f app/control-rs/Dockerfile ./app
#   （需先构建前端：app/ui → dist；COPY ui/dist → /app/web-dist）

# --- 1) 编译层：toolchain 只留在这里 ---
# 1.89 是当前 Cargo.lock 依赖树的最大 MSRV（uuid 1.29.3 需 1.89.0；encoding_rs/icu/utoipa 需 1.88）。
# 若日后新增依赖抬升 MSRV，这里需同步上调，否则 --locked 构建会报 "rustc X is not supported"。
FROM rust:1.89-slim-bookworm AS builder
WORKDIR /build/control-rs
COPY control-rs/Cargo.toml control-rs/Cargo.lock ./
COPY control-rs/src ./src
# --locked 保证镜像用的是 lock 文件里校验过的依赖版本，避免构建期漂移。
RUN cargo build --release --locked

# --- 2) 运行层：只有二进制 + 静态前端，攻击面最小 ---
FROM debian:bookworm-slim AS runtime
WORKDIR /app
# ca-certificates：模型连通性测试走 https；wget：容器自带健康探活。
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl wget tzdata \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --uid 1000 --create-home --shell /usr/sbin/nologin zw \
 && mkdir -p /data/logs && chown -R 1000:1000 /data
COPY --from=builder /build/control-rs/target/release/zhiwei-control /app/zhiwei-control
# 前端静态产物（面板同源服务 /api 与 UI）。
COPY ui/dist /app/web-dist
RUN chown -R 1000:1000 /app/web-dist
# 运行身份：不写 USER，继承基础镜像默认的 root。
# 面板必须读写挂载进来的 docker.sock 才能创建/管理应用容器：Linux 上该 socket 多为 root:docker
# （GID 因发行版而异），macOS Docker Desktop 上是 root:root 且无 docker 组映射——若镜像写死
# USER 1000:1000，非 root 在 macOS 必然 EACCES，新用户开箱即失败。docker.sock 本身已等同宿主
# root，非 root 运行无实质安全收益；真正的安全边界是「应用增删仅限系统管理员、docker API 不暴露前端」。
# 需要回退非 root 的用户可用 compose 的 ZW_PANEL_USER（镜像内已预建 uid 1000 的 zw 用户）。

# PANEL_DATA / ZW_SESSION_DAYS / APP_VERSION 与旧 Node 面板同口径；
# ZW_RS_BIND 监听端口（生产标准 8080，与 compose 端口映射一致）；
# ZW_UI_DIR 静态 UI 目录。
ENV PANEL_DATA=/data/registry.json \
    ZW_SESSION_DAYS=30 \
    ZW_RS_BIND=0.0.0.0:8080 \
    ZW_UI_DIR=/app/web-dist \
    TZ=Asia/Shanghai \
    ZW_SCHED_TZ=+08:00 \
    RUST_LOG=info
EXPOSE 8080

ARG APP_VERSION=dev
ENV APP_VERSION=${APP_VERSION} \
    ZW_VERSION=${APP_VERSION}
LABEL org.opencontainers.image.title="知微 面板" \
      org.opencontainers.image.description="Rust/axum 实现的知微面板（API + 反代 + 静态前端）" \
      org.opencontainers.image.version="${APP_VERSION}"

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD wget -q -O /dev/null http://127.0.0.1:8080/api/public/version || exit 1

CMD ["/app/zhiwei-control"]
