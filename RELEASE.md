# 发布流程（版本分支 + 快照模式）

自 **1.2.0** 起，本项目采用「版本分支 + snapshot 预发布」发布模式。此前「同版本覆盖正式 tag」的方式废止——正式 tag 一经发布永不覆盖，迭代一律走 snapshot。

## 版本分支模式

每个版本对应一个 `vx.y.z` 分支（如 `v1.2.0`）。**tag 用裸版本号（`1.2.0`），分支带 v 前缀（`v1.2.0`）**，二者永不重名、零 refs 歧义。生命周期如下：

1. **切分支**：**新开发版本的分支一律从 `main` 切出 `vx.y.z`**（x.y.z 为目标版本；此时 main 停留在上一个已发布状态）。本版本的全部开发、打磨都在该分支上进行，`main` 在合并回主前保持不受扰动。
2. **定稿**：在分支上更新 `VERSION`、`CHANGELOG.md`（并入已在 main 的功能条目）。
   已发布的版本分支（v1.0.1 / v1.1.0 / …）作为对应已发布版本的存档分支保留，其上的热修复走「从该分支切 hotfix/* → 修完合并回该版本分支并重打 patch tag」。
3. **snapshot 迭代**（见下节）：开发期镜像反复推 `x.y.z-snapshot[.N]` tag，可随意覆盖。
4. **正式发布**：打磨完毕后构建一次正式镜像，推 `x.y.z` + `latest` 多架构清单；在版本分支头打裸版本号 tag：`git tag x.y.z`；发 GitHub Release（Release 的 tag 名 = 裸版本号）。**发版以版本分支为准，tag 只是从分支打出的里程碑，不做独立 tag 发版。**
5. **合回 main**：`git checkout main && git merge --no-ff vx.y.z`，推送。版本分支可保留作存档；下一个版本的分支再从 main 切出。
6. **热修复**：已发布版本的修复从对应版本分支（或 tag）切 `hotfix/*`，修复后合并回**该版本分支**并重打 patch tag，再视情况合回 main。

## 双产物版本解耦（面板 / 应用镜像）

自 **1.2.1** 起面板镜像 `zhiwei-panel` 与桌面应用镜像 `zhiwei-wechat` 版本独立演进，各自发版、各自回滚：

| 产物 | 版本锚点 | Git 分支 | Git tag | 镜像 tag | 部署变量 |
|---|---|---|---|---|---|
| 面板 | `VERSION` + `CHANGELOG.md` | `vx.y.z-guesta.b.c`（如 `v1.3.0-guest1.1.0`） | 裸 `x.y.z`（如 `1.3.0`） | `zhiwei-panel:x.y.z` + `:latest` | `ZW_VERSION` |
| 桌面应用（guest） | `guest/VERSION` | 与面板共用 `vx.y.z-guesta.b.c` 分支 | `guest-a.b.c`（如 `guest-1.1.0`） | `zhiwei-wechat:a.b.c-snapshot`（验证后 `a.b.c` + `:latest`） | `ZW_WECHAT_TAG` |

- **同一分支承载两份源码，但两份产物不必同版发布**：面板修 bug 只打面板 tag，不重烘约 3GB 的 guest 镜像；guest 升级 Chromium / 烘入新运行依赖（如 1.1.0 的 sing-box）只打 `guest-*` tag，面板版本不动。
- **兼容矩阵**：新面板必须兼容上一版 guest（新能力在 guest 缺依赖时优雅降级，例如 GitHub 出口在 guest 1.0.1 上自动直连），新 guest 也必须兼容旧面板。升级顺序无强依赖，先升哪个都安全。
- **guest 独立热修**：仅在需要脱离面板版本线维护 guest 时，从对应 tag 切 `guest/a.b.x` 分支，修完打 `guest-a.b.(c+1)` 并合回当前开发分支。
- **分支命名 = 面板版本-guest 版本（定稿）**：分支名形如 `v1.3.0-guest1.1.0`——panel 段标识面板版本线，guest 段标识该分支当前对应的 guest 版本；同一面板版本线内 guest 连续升版时**重命名分支**（`v1.3.0-guest1.1.0` → `v1.3.0-guest1.1.1`），panel 段保持不变，一眼可见「这根分支烘的是哪个 guest」。guest 升版流程：改 `guest/VERSION` → 提交 → 打 `guest-a.b.c` tag → 发 `zhiwei-wechat:a.b.c(-snapshot)` 镜像 → `git branch -m v1.3.0-guest1.1.0 v1.3.0-guest1.1.1 && git push -u origin <新分支> && git push origin --delete <旧分支>`。
- **guest 升版节奏**：guest 按自身节奏走独立 semver——新增运行依赖 / 新应用支持 → minor；修 bug / 替换二进制 → patch；与面板版本号无任何联动。

## snapshot（预发布）规则

- **tag 形态**：`x.y.z-snapshot` 或带序号 `x.y.z-snapshot.N`（N 递增），**可反复覆盖推送**——这是 snapshot 的意义：迭代期不必污染任何正式 tag。
- **semver 语义**：`x.y.z-snapshot < x.y.z`（预发布低于正式版）；同 base 快照按序号比（`snapshot.2 > snapshot.1`）。
- **面板升级发现**：
  - 运行**正式版**的面板：更新检查只看得到正式版，snapshot 完全不可见，自动升级不受快照干扰；
  - 运行 **snapshot** 的面板：更新检查放宽到含 prerelease——推送更高的 `snapshot.N` 后，一键升级 / 自动升级即可跟进；同 base 正式版发布后自动升到正式版；
  - **指定版本升级 / 版本刷新**：关于页「指定版本升级」入口（或 `POST /api/admin/panel/upgrade` body `{"target": "1.2.0-snapshot"}`）可显式指定任意同 base 预发布 tag——用于从正式版首次引导到 snapshot；运行 snapshot 时在当前版本旁点「版本刷新」（`POST /api/admin/panel/refresh`）按当前 tag 同名覆盖重拉重建，不需输入版本号。版本保护对预发布流放行：同 base 预发布流的同名/低序号升级允许（`1.3.0-snapshot` 同名覆盖重发后可直接重升，`1.3.0-snapshot.2 → 1.3.0-snapshot` 亦放行）；跨 base 降级与正式版重复升级仍拒绝。
- **GitHub Release**：正式版发正式 Release；snapshot 可发 `prerelease` 标记的 Release（或只推镜像不发 Release，按需）。
- **镜像构建**：snapshot 镜像 `APP_VERSION=1.2.0-snapshot.2` 由构建参数注入，多架构清单只合并到 `x.y.z-snapshot[.N]`，**绝不合并进 `latest` / `x.y.z`**。

### guest（应用镜像）snapshot 流程

- **面板 snapshot 镜像**：开发分支期间由 `release.yml` 手动触发产出（`version` 输入填 `x.y.z-snapshot`），仅推 `:V`/`:V-amd64`/`:V-arm64`，不触碰 `latest` 与正式 tag；snapshot tag **按设计同名覆盖重发**，用户在「关于」页当前版本旁点「版本刷新」即可同名覆盖重升（面板版本保护对同 base 的预发布流放行——`1.3.0-snapshot` ↔ `1.3.0-snapshot.2` 互为覆盖迭代；跨 base 降级与正式版重复升级仍拒绝）。刷新接口会重拉当前具名镜像并比对 image ID：远端已覆盖才重建，无变化直接提示已是最新、不重启面板。**旧版面板一次性引导**：`bcfda1c` 之前的旧 guard 拒绝同名重升，关于页「版本刷新」在收到 404 时自动改用一次性引导别名 `refresh-bootstrap`（与当前快照同 digest、不是新版本号，旧 guard 对不可解析为 semver 的 tag 放行）拉新面板；全程在面板内完成，无需用户敲命令。guest 新版一律先只推 `zhiwei-wechat:a.b.c-snapshot[.N]`（多架构，可反复覆盖），不动 `a.b.c` / `latest`；在 NAS 实机验证通过后，才推 `a.b.c` + `latest` 正式 tag 并更新 README / RELEASE 口径（转正无需重新构建——同一 digest 直接别名推送）。
- **`latest` 语义**：`zhiwei-wechat:latest` 永远只指向最近一个**已验证**的正式版（当前 `1.0.1`）——snapshot 验证窗口期内，新部署与 `latest` 用户不会被带到未验证版本。实例教训：guest 1.1.0 开发期曾提前推过 `1.1.0` + `latest`（与 snapshot 同 digest），2026-12-27 已按本规则删除，待 NAS 实测通过后重发。
- **面板检查更新永不报告 snapshot 版本的 guest**（机制保证，无需开关）：
  - 面板对 guest 的更新检查是「**当前锁定 tag 的 digest 比较**」（`docker_image.rs::check_remote_image_newer`），不做 tag 枚举——锁定哪个 tag 就只比哪个 tag 的 manifest digest，snapshot tag 根本不进入视野；
  - 做 tag 枚举的只有 panel 侧检查（`release.rs::check_for_update`），它只查 `zhiwei-panel` 仓库且 `pick_best_stable` 排除一切 prerelease；
  - 因此：正式版用户锁 `1.0.1` → 只会看到 1.0.1 的 digest 变化；手动锁 `1.1.0-snapshot` → 只跟随该 snapshot，都不会被其它 snapshot 打扰。
- **手动升级到 snapshot**：全量切换走 系统管理 → 应用页 → 「指定版本升级」填 `a.b.c-snapshot` 确认（自动保存全局 tag → 拉取 → 全部应用重建，聊天记录保留）；**灰度实测**可对单个应用「指定镜像升级…」填 `a.b.c-snapshot`（仅该应用按独立 tag 重建，其他应用不动），实测通过后再全量切换。运维 → 镜像与网络不再暴露「应用镜像 tag」（已收敛到应用页两处入口），此处只管镜像源与出网代理。tag 校验允许字母数字与 `. _ -`，snapshot 形态直接可用。
- **迭代序号**：同一 guest 版本反复修补时递增 `a.b.c-snapshot.N`（可覆盖推送）；`docker_image.rs` 的本地回退、面板升级历史等机制对 snapshot tag 无特殊处理，行为与正式 tag 一致。

## 命令速查（以 1.2.0 为例）

```bash
# 切分支（一律从 main 切出）
git checkout main && git checkout -b v1.2.0

# snapshot 迭代（双架构构建 + 推送 x.y.z-snapshot.N，可覆盖）
#   版本串在构建参数与 docker commit 的 ENV 中体现（见镜像构建脚本/流程）

# 正式发布（分支头打裸版本号 tag）
git tag 1.2.0 && git push origin 1.2.0

# 合回 main
git checkout main && git merge --no-ff v1.2.0 && git push origin main
```
