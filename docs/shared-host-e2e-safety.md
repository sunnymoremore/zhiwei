# 共享 Docker 宿主上的 E2E 清理规则

**背景**：2027-01-02 晚，知微 1.3.1 发布前验证脚本在飞牛 NAS 上与生产面板共用 Docker host，清场时使用了模糊匹配，把生产应用的容器与数据卷一并删除（详见交接文档 `00-交接说明.md` 第 96 节）。面板自身数据未受影响，但三个应用卷（WorkBuddy 1、微信、GitHub 1）被新建空卷替换，无法从 Docker 恢复。

## 硬性规则

1. **只按显式 app id 清理**：只允许删除本次测试由 API 返回并记录的 `zhiwei-app-<id>` 容器、`zhiwei-data-<id>` 卷与 `<data-root>/zhiwei-data-<id>` 目录。
2. **禁止模糊匹配**：禁止 `docker ps -aq --filter "name=zhiwei-app-"`、`docker volume ls -q | grep zhiwei-data | xargs docker volume rm`、`docker rm -f $(docker ps ...)` 等任何会命中未在本次测试登记资源的写法。生产应用与测试应用共用 `zhiwei-app-<id>` / `zhiwei-data-<id>` 命名，模糊匹配必然越界。
3. **隔离测试面板**：测试 compose 必须使用独立目录、独立 `container_name`（例如 `zhiwei-panel-verify131`，禁止 `zhiwei-panel`）、独立端口与独立 `ZW_DATA_ROOT`；不要对可能包含生产 `container_name` 的项目执行 `docker compose down -v`。
4. **清理前先收集 id**：应用创建成功后立刻记录 id；脚本用 `trap EXIT` 按 id 清理，失败退出也不会遗漏或扩大范围。
5. **清理辅助脚本**：使用仓库内的 `scripts/zw-test-cleanup.sh --app-ids "<id1>,<id2>" [--panel-container ...] [--data-root ...] [--dry-run]`；它拒绝通配符/非法 id，拒绝删除生产面板 `zhiwei-panel`，只按显式 id 操作。
6. **共享宿主优先隔离**：条件允许时在独立 Docker 主机/独立 VM 上跑发布前验证；必须在共享宿主上跑时，先跑 `--dry-run` 核对删除清单，并保留生产应用的 `docker ps`/`docker volume ls` 前快照。

## 反例（事故脚本片段，禁止照抄）

```bash
# 错误：--filter name=zhiwei-app- 会匹配所有生产应用容器
docker rm -f $(docker ps -aq --filter "name=zhiwei-app-")

# 错误：grep zhiwei-data 会匹配所有生产数据卷；容器被删后这些卷变成未使用，随即被删除
docker volume ls -q | grep zhiwei-data | xargs -r docker volume rm
```

## 正确示例

```bash
D=/vol3/1000/app/zhiwei-verify-131
# 记录从 POST /api/admin/apps 返回的 app id，清理时只使用这些 id
scripts/zw-test-cleanup.sh \
  --app-ids "4ce213c460,a7ca424ea2" \
  --panel-container zhiwei-panel-verify131 \
  --data-root "$D/data-root" \
  --dry-run
```

## 聊天备份恢复注意（1.3.1 / 1.4.0-snapshot）

内置「聊天备份恢复」当前实现会把整份 tar.gz 读入面板内存再解压（`chatbackup.rs` 的 `restore_backup`），且解包目标为容器 `/` 而非 `/config`。在面板 `mem_limit: 1g` 下，4.4GB 级别的微信全量备份不可直接用内置按钮恢复；需要恢复时走人工受控流程：停应用 → 先备份当前卷 → 按备份链先解全量再解增量 → 校验文件与权限 → 启动。该缺陷已列入待修项。
